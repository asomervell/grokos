//! Host-testable compositor input decoding.
#![cfg_attr(not(test), no_std)]
extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod input;
pub mod options;
