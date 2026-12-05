#import <Cocoa/Cocoa.h>

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc != 2) return 2;
        NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL pixelsWide:1024 pixelsHigh:1024 bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:0];
        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithBitmapImageRep:bitmap];
        [[NSColor colorWithCalibratedWhite:0.10 alpha:1] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(32, 32, 960, 960) xRadius:216 yRadius:216] fill];
        NSBezierPath *body = NSBezierPath.bezierPath;
        [body moveToPoint:NSMakePoint(268, 326)];
        [body curveToPoint:NSMakePoint(304, 736) controlPoint1:NSMakePoint(244, 414) controlPoint2:NSMakePoint(260, 654)];
        [body curveToPoint:NSMakePoint(432, 796) controlPoint1:NSMakePoint(328, 798) controlPoint2:NSMakePoint(370, 832)];
        [body curveToPoint:NSMakePoint(782, 532) controlPoint1:NSMakePoint(552, 724) controlPoint2:NSMakePoint(778, 622)];
        [body curveToPoint:NSMakePoint(672, 380) controlPoint1:NSMakePoint(798, 470) controlPoint2:NSMakePoint(734, 418)];
        [body curveToPoint:NSMakePoint(336, 246) controlPoint1:NSMakePoint(534, 298) controlPoint2:NSMakePoint(414, 210)];
        [body curveToPoint:NSMakePoint(268, 326) controlPoint1:NSMakePoint(300, 258) controlPoint2:NSMakePoint(278, 280)];
        [body closePath];
        [[NSColor colorWithCalibratedWhite:0.94 alpha:1] setFill];
        [body fill];
        [[NSColor colorWithCalibratedWhite:0.10 alpha:1] setStroke];
        NSBezierPath *eyes = NSBezierPath.bezierPath;
        eyes.lineWidth = 52;
        eyes.lineCapStyle = NSLineCapStyleRound;
        [eyes moveToPoint:NSMakePoint(446, 601)]; [eyes lineToPoint:NSMakePoint(474, 555)];
        [eyes moveToPoint:NSMakePoint(552, 649)]; [eyes lineToPoint:NSMakePoint(580, 603)];
        [eyes stroke];
        [NSGraphicsContext restoreGraphicsState];
        NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        return [png writeToFile:[NSString stringWithUTF8String:argv[1]] atomically:YES] ? 0 : 1;
    }
}
