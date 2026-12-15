#![allow(clippy::not_unsafe_ptr_arg_deref)]
use std::ffi::CStr;
use std::os::raw::c_char;

use mruby_compiler2_sys::MRubyCompiler2Context;
#[cfg(target_arch = "wasm32")]
use std::rc::Rc;

#[cfg(target_arch = "wasm32")]
use mrubyedge::RObject;
#[cfg(target_arch = "wasm32")]
use mrubyedge::VM;
use mrubyedge::yamrb::helpers::{mrb_call_inspect, mrb_define_singleton_cmethod};

// JavaScript callback for system messages
#[cfg(target_arch = "wasm32")]
unsafe extern "C" {
    fn systemMessage(msg: *const c_char);

    fn getTimeSec() -> u64;
    fn getTimeNanosec() -> u32;
    fn getOffset() -> u32;
}

/// Wrapper function for systemMessage that accepts any type implementing Into<String>
#[cfg(target_arch = "wasm32")]
fn system_message(msg: impl Into<String>) {
    unsafe {
        let msg_string = msg.into();
        let c_msg = std::ffi::CString::new(msg_string)
            .unwrap_or_else(|_| std::ffi::CString::new("(conversion error)").unwrap());
        systemMessage(c_msg.as_ptr());
    }
}

#[cfg(target_arch = "wasm32")]
fn mrb_playground_time_source(
    _vm: &mut VM,
    _args: &[Rc<RObject>],
) -> Result<Rc<RObject>, mrubyedge::Error> {
    unsafe {
        let sec = getTimeSec();
        let nanosec = getTimeNanosec();
        let offset = getOffset();
        let arr = vec![
            RObject::integer(sec as i64).to_refcount_assigned(),
            RObject::integer(nanosec as i64).to_refcount_assigned(),
            RObject::integer(offset as i64).to_refcount_assigned(),
        ];
        Ok(RObject::array(arr).to_refcount_assigned())
    }
}

fn main() {
    #[cfg(target_arch = "wasm32")]
    system_message("Environment initialized!");
}

/// Compiles Ruby source code into RITE bytecode and returns a pointer to it.
/// Returns null on compilation failure.
#[unsafe(no_mangle)]
pub extern "C" fn compile_ruby_script(text_ptr: *const c_char) -> *const u8 {
    unsafe {
        let c_str = CStr::from_ptr(text_ptr);
        let text = c_str.to_str().unwrap_or("");

        let mut context = MRubyCompiler2Context::new();

        let mrb = match context.compile(text) {
            Ok(bytecode) => bytecode,
            Err(e) => {
                eprintln!("Compilation error: {}", e);
                return std::ptr::null();
            }
        };

        mrb.leak().as_mut_ptr()
    }
}

/// Creates a VM on the fly and executes Ruby code to get the Ruby version
/// Returns a pointer to a C string like "mruby/edge - v3.3.0"
/// The returned string should be read with UTF8ToString() in JavaScript
#[unsafe(no_mangle)]
pub extern "C" fn show_ruby_version() -> *const c_char {
    let code = "\"#{RUBY_ENGINE} - v#{RUBY_VERSION}\"";

    // Compile the Ruby script
    let mrb = match unsafe { MRubyCompiler2Context::new().compile(code) } {
        Ok(bytecode) => bytecode,
        Err(e) => {
            let error_msg = format!("! Compilation error: {}", e);
            return std::ffi::CString::new(error_msg)
                .unwrap_or_else(|_| std::ffi::CString::new("Compilation error").unwrap())
                .into_raw();
        }
    };

    // Load and execute the bytecode
    let mut rite = match mrubyedge::rite::load(&mrb) {
        Ok(r) => r,
        Err(e) => {
            let error_msg = format!("! Failed to load bytecode: {:?}", e);
            return std::ffi::CString::new(error_msg)
                .unwrap_or_else(|_| std::ffi::CString::new("Bytecode load error").unwrap())
                .into_raw();
        }
    };

    let mut vm = mrubyedge::yamrb::vm::VM::open(&mut rite);

    // Execute the script and handle exceptions
    let result = match vm.run() {
        Ok(r) => r,
        Err(e) => {
            let error_msg = format!("! Runtime error: {:?}", e);
            return std::ffi::CString::new(error_msg)
                .unwrap_or_else(|_| std::ffi::CString::new("! Runtime error").unwrap())
                .into_raw();
        }
    };

    // Convert result to string
    let result_string: String = match result.as_ref().try_into() {
        Ok(s) => s,
        Err(e) => {
            format!("! Type Mismatch {}", e)
        }
    };

    // Convert to C string and return pointer
    std::ffi::CString::new(result_string)
        .unwrap_or_else(|_| std::ffi::CString::new("! conversion error").unwrap())
        .into_raw()
}

// Function called from JavaScript
// Receives Ruby script and optional random seed, executes it, and outputs the result
#[unsafe(no_mangle)]
pub extern "C" fn load_ruby_script(text_ptr: *const c_char, seed: u32) {
    unsafe {
        // Convert C string to Rust string
        let c_str = CStr::from_ptr(text_ptr);
        let text = c_str.to_str().unwrap_or("");

        let mut context = MRubyCompiler2Context::new();

        // Prepend Random.srand if seed is provided
        let code_with_seed = if seed != 0 {
            format!("Random.srand({}); {}", seed, text)
        } else {
            text.to_string()
        };

        // Compile the Ruby script
        let mrb = match context.compile(&code_with_seed) {
            Ok(bytecode) => bytecode,
            Err(e) => {
                #[cfg(target_arch = "wasm32")]
                {
                    system_message(format!("Compilation error: {}", e));
                    system_message("This may be a platform bug");
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    eprintln!("Compilation error: {}", e);
                    eprintln!("This may be a platform bug");
                }
                return;
            }
        };

        // Load and execute the bytecode
        let mut rite = match mrubyedge::rite::load(&mrb) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Failed to load bytecode: {:?}", e);
                return;
            }
        };

        let mut vm = mrubyedge::yamrb::vm::VM::open(&mut rite);
        mrubyedge_serde_json::init_json(&mut vm);
        mrubyedge_math::init_math(&mut vm);
        mrubyedge_time::init_time(&mut vm);
        // Register compat after init_math, which skips an existing Math module.
        if let Err(e) = mrubyedge::compat::register(&mut vm) {
            eprintln!("Failed to register Ruby compatibility methods: {:?}", e);
            return;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let time_class_obj = vm
                .get_const_by_name("Time")
                .expect("Failed to define Time class");
            mrb_define_singleton_cmethod(
                &mut vm,
                time_class_obj,
                "__source",
                Box::new(mrb_playground_time_source),
            );
        }

        // Execute the script and handle exceptions
        let result = match vm.run() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Runtime error: {:?}", e);
                return;
            }
        };

        // Convert result to inspect string
        let result_as_inspect: String = match mrb_call_inspect(&mut vm, result) {
            Ok(inspect_value) => match inspect_value.as_ref().try_into() {
                Ok(s) => s,
                Err(_) => {
                    eprintln!("Failed to convert inspect result to string");
                    return;
                }
            },
            Err(e) => {
                eprintln!("Failed to call inspect: {:?}", e);
                return;
            }
        };

        // Output result using JavaScript callback
        #[cfg(target_arch = "wasm32")]
        system_message(format!("Result: {}", result_as_inspect));
        #[cfg(not(target_arch = "wasm32"))]
        println!("Result: {}", result_as_inspect);
    }
}
