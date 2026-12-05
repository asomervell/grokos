//! Guest entry point; all Grok service traffic originates inside vibeOS.

#![no_std]
#![no_main]

extern crate alloc;

vibe_rt::entry!(main);

fn main() -> i32 {
    let demo = grok_native_guest::demo::requested(vibe_rt::process::args());
    match grok_native_guest::worker::start_with_demo(demo) {
        Ok(backend) => grok_native_guest::ui::run(backend),
        Err(error) => {
            vibe_rt::println!("grok: {error}");
            1
        }
    }
}
