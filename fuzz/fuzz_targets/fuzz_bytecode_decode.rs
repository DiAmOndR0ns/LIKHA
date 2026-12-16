#![no_main]

use libfuzzer_sys::fuzz_target;
use likha::bytecode::BytecodeModule;

fuzz_target!(|data: &[u8]| {
    if let Ok(module) = BytecodeModule::decode(data) {
        let _ = module.validate();
    }
});
