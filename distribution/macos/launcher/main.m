#import <Cocoa/Cocoa.h>
#import <CommonCrypto/CommonDigest.h>
#import <dispatch/dispatch.h>
#include <arpa/inet.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>

static BOOL ValidLoginURL(NSString *value) {
    if (![value isKindOfClass:NSString.class] || value.length > 4096 ||
        ![value isEqualToString:[value stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]] ||
        [value rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound) return NO;
    NSURLComponents *url = [NSURLComponents componentsWithString:value];
    if (![url.scheme isEqualToString:@"https"] || ![url.host isEqualToString:@"cursor.com"] ||
        ![url.path isEqualToString:@"/loginDeepControl"] || url.user || url.password || url.port || url.fragment) return NO;
    NSSet *allowed = [NSSet setWithArray:@[@"challenge", @"uuid", @"mode", @"redirectTarget", @"supportsSelectedTeamLogin"]];
    NSMutableDictionary *query = NSMutableDictionary.dictionary;
    for (NSURLQueryItem *item in url.queryItems) {
        if (![allowed containsObject:item.name] || query[item.name] || !item.value) return NO;
        query[item.name] = item.value;
    }
    if (![query[@"mode"] isEqualToString:@"login"] || ![query[@"redirectTarget"] isEqualToString:@"sand"]) return NO;
    NSPredicate *challenge = [NSPredicate predicateWithFormat:@"SELF MATCHES %@", @"[A-Za-z0-9_-]{43}"];
    NSPredicate *uuid = [NSPredicate predicateWithFormat:@"SELF MATCHES %@", @"[a-fA-F0-9-]{36}"];
    return query[@"challenge"] && query[@"uuid"] && [challenge evaluateWithObject:query[@"challenge"]] && [uuid evaluateWithObject:query[@"uuid"]];
}

static BOOL ValidBrowserURL(NSString *value) {
    if (ValidLoginURL(value)) return YES;
    if (![value isKindOfClass:NSString.class]) return NO;
    return [value isEqualToString:@"https://cursor.com/dashboard?tab=billing"] ||
           [value isEqualToString:@"https://cursor.com/dashboard/spending"];
}

static NSString *BrowserRequestKey(NSString *url, id requestID) {
    if (![requestID isKindOfClass:NSNumber.class] ||
        CFGetTypeID((__bridge CFTypeRef)requestID) == CFBooleanGetTypeID() ||
        strcmp([requestID objCType], @encode(double)) == 0 ||
        strcmp([requestID objCType], @encode(float)) == 0) return url;
    unsigned long long value = [requestID unsignedLongLongValue];
    if (value == 0 || [requestID compare:@(value)] != NSOrderedSame) return url;
    return [NSString stringWithFormat:@"request:%llu:%@", value, url];
}

static NSString *Digest(NSData *data) {
    unsigned char hash[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(data.bytes, (CC_LONG)data.length, hash);
    NSMutableString *out = NSMutableString.string;
    for (NSUInteger i = 0; i < sizeof(hash); i++) [out appendFormat:@"%02x", hash[i]];
    return out;
}

static int AvailablePort(void) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    struct sockaddr_in addr = { .sin_len = sizeof(addr), .sin_family = AF_INET, .sin_port = 0 };
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    socklen_t len = sizeof(addr);
    int port = -1;
    if (bind(fd, (struct sockaddr *)&addr, sizeof(addr)) == 0 && getsockname(fd, (struct sockaddr *)&addr, &len) == 0) port = ntohs(addr.sin_port);
    close(fd);
    return port;
}

@interface Launcher : NSObject <NSApplicationDelegate, NSURLSessionDataDelegate>
@property NSTask *task;
@property NSURLSession *session;
@property NSTimer *timer;
@property NSMutableData *responseData;
@property NSMutableOrderedSet<NSString *> *opened;
@property dispatch_source_t terminationSignal;
@property int lockFD;
@property int port;
@property BOOL polling;
@property BOOL responseAllowed;
@end

@implementation Launcher
- (void)fail:(NSString *)message {
    NSAlert *alert = NSAlert.new;
    alert.messageText = @"GrokOS couldn’t start";
    alert.informativeText = message;
    alert.alertStyle = NSAlertStyleCritical;
    [NSApp activateIgnoringOtherApps:YES];
    [alert runModal];
    [NSApp terminate:nil];
}
- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    umask(0077);
    self.lockFD = -1;
    NSFileManager *fm = NSFileManager.defaultManager;
    NSURL *support = [fm URLsForDirectory:NSApplicationSupportDirectory inDomains:NSUserDomainMask].firstObject;
    NSURL *dataDir = [support URLByAppendingPathComponent:@"GrokOS" isDirectory:YES];
    NSError *error = nil;
    if (![fm createDirectoryAtURL:dataDir withIntermediateDirectories:YES attributes:@{NSFilePosixPermissions:@0700} error:&error]) {
        [self fail:@"Your local data folder could not be created."]; return;
    }
    struct stat info;
    if (lstat(dataDir.fileSystemRepresentation, &info) != 0 || !S_ISDIR(info.st_mode) || info.st_uid != geteuid()) {
        [self fail:@"Your local data folder is not a private folder owned by this account."]; return;
    }
    chmod(dataDir.fileSystemRepresentation, 0700);
    NSURL *lock = [dataDir URLByAppendingPathComponent:@"run.lock"];
    self.lockFD = open(lock.fileSystemRepresentation, O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (self.lockFD < 0 || fstat(self.lockFD, &info) != 0 || !S_ISREG(info.st_mode) || info.st_uid != geteuid()) {
        [self fail:@"Your local workspace could not be locked."]; return;
    }
    if (flock(self.lockFD, LOCK_EX | LOCK_NB) != 0) {
        NSArray *running = [NSRunningApplication runningApplicationsWithBundleIdentifier:@"org.grokos.runtime"];
        [running.firstObject activateWithOptions:0];
        [NSApp terminate:nil]; return;
    }
    NSURL *disk = [dataDir URLByAppendingPathComponent:@"workspace.img"];
    int diskFD = open(disk.fileSystemRepresentation, O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW, 0600);
    if (diskFD >= 0) {
        int result = ftruncate(diskFD, 16 * 1024 * 1024);
        close(diskFD);
        if (result != 0) { unlink(disk.fileSystemRepresentation); [self fail:@"Your local workspace could not be created."]; return; }
    } else if (errno != EEXIST) {
        [self fail:@"Your local workspace could not be opened."]; return;
    }
    if (lstat(disk.fileSystemRepresentation, &info) != 0 || !S_ISREG(info.st_mode) || info.st_uid != geteuid()) {
        [self fail:@"The local workspace is not a regular file owned by this account."]; return;
    }
    NSURL *resources = NSBundle.mainBundle.resourceURL;
    NSURL *kernel = [resources URLByAppendingPathComponent:@"kernel.bin"];
    NSURL *system = [resources URLByAppendingPathComponent:@"system.img"];
    NSDictionary *manifest = [NSDictionary dictionaryWithContentsOfURL:[resources URLByAppendingPathComponent:@"Boot.plist"]];
    for (NSURL *file in @[kernel, system]) {
        NSData *data = [NSData dataWithContentsOfURL:file options:NSDataReadingMappedIfSafe error:&error];
        if (!data || ![Digest(data) isEqualToString:manifest[file.lastPathComponent]]) {
            [self fail:@"The application is incomplete or damaged. Download a new copy of GrokOS."]; return;
        }
    }
    self.port = AvailablePort();
    if (self.port < 1024) { [self fail:@"A local connection could not be created."]; return; }
    NSURL *runtime = [resources URLByAppendingPathComponent:@"Runtime.app/Contents/MacOS/qemu-system-aarch64"];
    NSURL *log = [dataDir URLByAppendingPathComponent:@"runtime.log"];
    int logFD = open(log.fileSystemRepresentation, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW, 0600);
    if (logFD < 0) { [self fail:@"The local runtime log could not be opened."]; return; }
    NSFileHandle *logFile = [[NSFileHandle alloc] initWithFileDescriptor:logFD closeOnDealloc:YES];
    self.task = NSTask.new;
    self.task.executableURL = runtime;
    self.task.currentDirectoryURL = dataDir;
    self.task.standardInput = NSFileHandle.fileHandleWithNullDevice;
    self.task.standardOutput = logFile;
    self.task.standardError = logFile;
    NSInteger offset = NSTimeZone.localTimeZone.secondsFromGMT / 60;
    NSString *drivePath = [disk.path stringByReplacingOccurrencesOfString:@"," withString:@",,"];
    self.task.arguments = @[@"-machine", @"virt,gic-version=3", @"-accel", @"hvf", @"-cpu", @"host",
        @"-smp", @"1", @"-m", @"256M", @"-nodefaults", @"-no-reboot", @"-display", @"cocoa,zoom-to-fit=on,zoom-interpolation=on",
        @"-serial", @"stdio", @"-monitor", @"none", @"-kernel", kernel.path, @"-initrd", system.path,
        @"-append", [NSString stringWithFormat:@"hosttz=%ld autostart=/bin/grok res=2560x1600 scale=200", (long)offset], @"-global", @"virtio-mmio.force-legacy=false",
        @"-device", @"virtio-gpu-device,xres=2560,yres=1600", @"-device", @"virtio-keyboard-device", @"-device", @"virtio-tablet-device",
        @"-device", @"virtio-rng-device", @"-netdev", [NSString stringWithFormat:@"user,id=n0,hostfwd=tcp:127.0.0.1:%d-:4827", self.port],
        @"-device", @"virtio-net-device,netdev=n0", @"-drive", [NSString stringWithFormat:@"if=none,id=hd0,format=raw,file=%@", drivePath],
        @"-device", @"virtio-blk-device,drive=hd0"];
    self.task.environment = @{@"HOME":NSHomeDirectory(), @"PATH":@"/usr/bin:/bin", @"TMPDIR":NSTemporaryDirectory(), @"LANG":@"en_US.UTF-8"};
    __weak Launcher *weakSelf = self;
    self.task.terminationHandler = ^(NSTask *task) {
        dispatch_async(dispatch_get_main_queue(), ^{
            Launcher *owner = weakSelf;
            if (task.terminationStatus != 0 && owner) [owner fail:@"The virtual machine stopped unexpectedly. Its log is in your GrokOS application data folder."];
            else [NSApp terminate:nil];
        });
    };
    if (![self.task launchAndReturnError:&error]) { [self fail:@"The bundled virtual machine could not be launched."]; return; }
    self.opened = NSMutableOrderedSet.orderedSet;
    NSURLSessionConfiguration *config = NSURLSessionConfiguration.ephemeralSessionConfiguration;
    config.timeoutIntervalForRequest = 2;
    config.timeoutIntervalForResource = 3;
    config.URLCache = nil;
    self.session = [NSURLSession sessionWithConfiguration:config delegate:self delegateQueue:NSOperationQueue.mainQueue];
    self.timer = [NSTimer scheduledTimerWithTimeInterval:1 target:self selector:@selector(poll:) userInfo:nil repeats:YES];
    signal(SIGTERM, SIG_IGN);
    self.terminationSignal = dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL, SIGTERM, 0, dispatch_get_main_queue());
    dispatch_source_set_event_handler(self.terminationSignal, ^{ [NSApp terminate:nil]; });
    dispatch_resume(self.terminationSignal);
}
- (void)poll:(NSTimer *)timer {
    (void)timer;
    if (self.polling || !self.task.running) return;
    self.polling = YES;
    self.responseAllowed = NO;
    self.responseData = NSMutableData.data;
    NSURL *url = [NSURL URLWithString:[NSString stringWithFormat:@"http://127.0.0.1:%d/auth-url", self.port]];
    [[self.session dataTaskWithURL:url] resume];
}
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task willPerformHTTPRedirection:(NSHTTPURLResponse *)response newRequest:(NSURLRequest *)request completionHandler:(void (^)(NSURLRequest *))completionHandler {
    (void)session; (void)task; (void)response; (void)request;
    completionHandler(nil);
}
- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)task didReceiveResponse:(NSURLResponse *)response completionHandler:(void (^)(NSURLSessionResponseDisposition))completionHandler {
    (void)session; (void)task;
    self.responseAllowed = [response isKindOfClass:NSHTTPURLResponse.class] && ((NSHTTPURLResponse *)response).statusCode == 200 && response.expectedContentLength <= 8192;
    completionHandler(self.responseAllowed ? NSURLSessionResponseAllow : NSURLSessionResponseCancel);
}
- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)task didReceiveData:(NSData *)data {
    (void)session;
    if (self.responseData.length + data.length > 8192) { self.responseAllowed = NO; [task cancel]; return; }
    [self.responseData appendData:data];
}
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didCompleteWithError:(NSError *)error {
    (void)session; (void)task;
    if (!error && self.responseAllowed) {
        id json = [NSJSONSerialization JSONObjectWithData:self.responseData options:0 error:nil];
        NSString *url = [json isKindOfClass:NSDictionary.class] ? json[@"url"] : nil;
        NSString *requestKey = ValidBrowserURL(url) ? BrowserRequestKey(url, json[@"requestId"]) : nil;
        if (requestKey && ![self.opened containsObject:requestKey]) {
            if (self.opened.count == 32) [self.opened removeObjectAtIndex:0];
            [self.opened addObject:requestKey];
            [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:url]];
        }
    }
    self.responseData = nil;
    self.polling = NO;
}
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender {
    (void)sender;
    [self.timer invalidate];
    [self.session invalidateAndCancel];
    self.task.terminationHandler = nil;
    if (self.task.running) {
        pid_t pid = self.task.processIdentifier;
        [self.task terminate];
        for (int attempt = 0; attempt < 60 && self.task.running; attempt++) usleep(50000);
        if (self.task.running) kill(pid, SIGKILL);
        [self.task waitUntilExit];
    }
    if (self.lockFD >= 0) { close(self.lockFD); self.lockFD = -1; }
    return NSTerminateNow;
}
@end

static int SelfTest(void) {
    NSString *good = @"https://cursor.com/loginDeepControl?challenge=abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG&uuid=00000000-0000-0000-0000-000000000000&mode=login&redirectTarget=sand";
    NSArray *bad = @[[good stringByReplacingOccurrencesOfString:@"https://" withString:@"http://"],
        [good stringByReplacingOccurrencesOfString:@"cursor.com/" withString:@"cursor.com.evil/"],
        [good stringByAppendingString:@"&mode=login"], [good stringByAppendingString:@"#fragment"],
        [good stringByAppendingString:@"&secret=x"], [@" " stringByAppendingString:good],
        [good stringByReplacingOccurrencesOfString:@"challenge=a" withString:@"challenge="],
        [good stringByReplacingOccurrencesOfString:@"cursor.com/" withString:@"user@cursor.com/"],
        [good stringByReplacingOccurrencesOfString:@"cursor.com/" withString:@"cursor.com:443/"]];
    if (!ValidLoginURL(good)) return 1;
    for (NSString *value in bad) if (ValidLoginURL(value)) return 2;
    NSArray *accountLinks = @[@"https://cursor.com/dashboard?tab=billing",
                              @"https://cursor.com/dashboard/spending"];
    for (NSString *value in accountLinks) {
        if (!ValidBrowserURL(value) || ValidLoginURL(value)) return 3;
    }
    NSArray *badAccountLinks = @[@"http://cursor.com/dashboard?tab=billing",
        @"https://cursor.com.evil/dashboard?tab=billing",
        @"https://user@cursor.com/dashboard?tab=billing",
        @"https://cursor.com:443/dashboard?tab=billing",
        @"https://cursor.com/dashboard?tab=billing&extra=1",
        @"https://cursor.com/dashboard?tab=billing#fragment",
        @"https://cursor.com/dashboard?tab=billing#",
        @"https://cursor.com/dashboard?tab=%62illing",
        @"https://cursor.com/dashboard?tab=billing&tab=billing",
        @"https://cursor.com/dashboard/spending?",
        @"https://cursor.com/dashboard/spending/",
        @"https://cursor.com/dashboard/spending#",
        @" https://cursor.com/dashboard/spending",
        @"https://cursor.com/dashboard/spending\n",
        @"https://cursor.com/dashboard/spending\x7f",
        @"https://CURSOR.COM/dashboard/spending"];
    if (!ValidBrowserURL(good)) return 4;
    for (NSString *value in bad) if (ValidBrowserURL(value)) return 5;
    for (NSString *value in badAccountLinks) if (ValidBrowserURL(value)) return 6;
    if (ValidBrowserURL((NSString *)@42)) return 7;
    NSString *billing = accountLinks.firstObject;
    if ([BrowserRequestKey(billing, @1) isEqualToString:BrowserRequestKey(billing, @2)]) return 8;
    if (![BrowserRequestKey(billing, @1) isEqualToString:BrowserRequestKey(billing, @1)]) return 9;
    if ([BrowserRequestKey(billing, @1) isEqualToString:BrowserRequestKey(accountLinks.lastObject, @1)]) return 10;
    for (id requestID in @[@0, @(-1), @YES, @1.5, @"2", NSNull.null]) {
        if (![BrowserRequestKey(billing, requestID) isEqualToString:billing]) return 11;
    }
    printf("Launcher URL validation: %lu checks passed\n",
           (unsigned long)(1 + bad.count + accountLinks.count + 1 + bad.count + badAccountLinks.count + 1 + 9));
    return 0;
}
int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc == 2 && strcmp(argv[1], "--self-test") == 0) return SelfTest();
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        Launcher *launcher = Launcher.new;
        app.delegate = launcher;
        [app run];
    }
    return 0;
}
