use crate::ort_api::{OrtApi, OrtApiBase, OrtEnv, OrtMemoryInfo, OrtSession, OrtSessionOptions, OrtStatus, OrtValue};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;

pub struct Session {
    api: &'static OrtApi,
    env: *mut OrtEnv,
    session: *mut OrtSession,
    options: *mut OrtSessionOptions,
    memory: *mut OrtMemoryInfo,
}

unsafe impl Send for Session {}

impl Session {
    pub fn open(model: &Path, threads: i32) -> Result<Self, String> {
        let api = api()?;
        unsafe {
            // Releases any handle created so far if a later step fails.
            let mut partial = PartialInit { api, env: ptr::null_mut(), options: ptr::null_mut(), session: ptr::null_mut(), memory: ptr::null_mut() };
            let name = CString::new("memthena").unwrap();
            check(api, (api.CreateEnv)(2, name.as_ptr(), &mut partial.env))?;
            check(api, (api.CreateSessionOptions)(&mut partial.options))?;
            check(api, (api.SetIntraOpNumThreads)(partial.options, threads.max(1)))?;
            check(api, (api.SetInterOpNumThreads)(partial.options, 1))?;
            let path = CString::new(model.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
            check(api, (api.CreateSession)(partial.env, path.as_ptr(), partial.options, &mut partial.session))?;
            check(api, (api.CreateCpuMemoryInfo)(1, 0, &mut partial.memory))?;
            let opened = Self { api, env: partial.env, session: partial.session, options: partial.options, memory: partial.memory };
            partial.env = ptr::null_mut();
            partial.options = ptr::null_mut();
            partial.session = ptr::null_mut();
            partial.memory = ptr::null_mut();
            Ok(opened)
        }
    }

    pub fn run(&self, ids: &[i64], mask: &[i64], batch: usize, width: usize, outputs: &[(&str, usize)]) -> Result<Vec<Vec<f32>>, String> {
        unsafe {
            let Some(expect) = batch.checked_mul(width) else {
                return Err("onnx input shape overflows".into());
            };
            if ids.len() != expect || mask.len() != expect {
                return Err("onnx input length does not match shape".into());
            }
            let Some(input_bytes) = expect.checked_mul(8) else {
                return Err("onnx input byte length overflows".into());
            };
            let shape = [batch as i64, width as i64];
            let mut ids = ids.to_vec();
            let mut mask = mask.to_vec();
            let mut in0 = ptr::null_mut();
            let mut in1 = ptr::null_mut();
            check(self.api, (self.api.CreateTensorWithDataAsOrtValue)(self.memory, ids.as_mut_ptr() as *mut c_void, input_bytes, shape.as_ptr(), 2, 7, &mut in0))?;
            check(self.api, (self.api.CreateTensorWithDataAsOrtValue)(self.memory, mask.as_mut_ptr() as *mut c_void, input_bytes, shape.as_ptr(), 2, 7, &mut in1))?;
            let in_names = [CString::new("input_ids").unwrap(), CString::new("attention_mask").unwrap()];
            let in_ptrs = [in_names[0].as_ptr(), in_names[1].as_ptr()];
            let inputs = [in0 as *const OrtValue, in1 as *const OrtValue];
            let out_names: Vec<CString> = outputs.iter().map(|n| CString::new(n.0).unwrap()).collect();
            let out_ptrs: Vec<*const c_char> = out_names.iter().map(|n| n.as_ptr()).collect();
            let mut out_vals = vec![ptr::null_mut(); outputs.len()];
            let status = (self.api.Run)(self.session, ptr::null(), in_ptrs.as_ptr(), inputs.as_ptr(), 2, out_ptrs.as_ptr(), outputs.len(), out_vals.as_mut_ptr());
            (self.api.ReleaseValue)(in0);
            (self.api.ReleaseValue)(in1);
            if let Err(err) = check(self.api, status) {
                release_values(self.api, &out_vals);
                return Err(err);
            }
            let mut result = Vec::new();
            for (value, (_, cols)) in out_vals.iter().zip(outputs.iter()) {
                match read_f32_tensor(self.api, *value, batch, *cols) {
                    Ok(values) => result.push(values),
                    Err(err) => {
                        release_values(self.api, &out_vals);
                        return Err(err);
                    }
                }
            }
            release_values(self.api, &out_vals);
            Ok(result)
        }
    }
}

struct PartialInit {
    api: &'static OrtApi,
    env: *mut OrtEnv,
    options: *mut OrtSessionOptions,
    session: *mut OrtSession,
    memory: *mut OrtMemoryInfo,
}

impl Drop for PartialInit {
    fn drop(&mut self) {
        unsafe {
            if !self.memory.is_null() { (self.api.ReleaseMemoryInfo)(self.memory); }
            if !self.session.is_null() { (self.api.ReleaseSession)(self.session); }
            if !self.options.is_null() { (self.api.ReleaseSessionOptions)(self.options); }
            if !self.env.is_null() { (self.api.ReleaseEnv)(self.env); }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if !self.memory.is_null() { (self.api.ReleaseMemoryInfo)(self.memory); }
            if !self.session.is_null() { (self.api.ReleaseSession)(self.session); }
            if !self.options.is_null() { (self.api.ReleaseSessionOptions)(self.options); }
            if !self.env.is_null() { (self.api.ReleaseEnv)(self.env); }
        }
    }
}

const ONNX_TYPE_TENSOR: i32 = 1;
const ONNX_FLOAT: i32 = 1;

unsafe fn release_values(api: &OrtApi, values: &[*mut OrtValue]) {
    for value in values {
        if !value.is_null() {
            (api.ReleaseValue)(*value);
        }
    }
}

unsafe fn read_f32_tensor(api: &OrtApi, value: *mut OrtValue, batch: usize, cols: usize) -> Result<Vec<f32>, String> {
    if value.is_null() {
        return Err("onnx output tensor is missing".into());
    }
    let Some(expect) = batch.checked_mul(cols) else {
        return Err("onnx output shape overflows".into());
    };
    let Some(expect_bytes) = expect.checked_mul(std::mem::size_of::<f32>()) else {
        return Err("onnx output byte length overflows".into());
    };
    let mut info = ptr::null_mut();
    check(api, (api.GetTypeInfo)(value, &mut info))?;
    if info.is_null() {
        return Err("onnx output type info is missing".into());
    }
    let parsed = read_f32_tensor_info(api, value, info, batch, cols, expect, expect_bytes);
    (api.ReleaseTypeInfo)(info);
    parsed
}

unsafe fn read_f32_tensor_info(
    api: &OrtApi,
    value: *mut OrtValue,
    info: *mut crate::ort_api::OrtTypeInfo,
    batch: usize,
    cols: usize,
    expect: usize,
    expect_bytes: usize,
) -> Result<Vec<f32>, String> {
    let mut onnx_type = 0i32;
    check(api, (api.GetOnnxTypeFromTypeInfo)(info, &mut onnx_type))?;
    if onnx_type != ONNX_TYPE_TENSOR {
        return Err("onnx output is not a tensor".into());
    }
    let mut tensor = ptr::null();
    check(api, (api.CastTypeInfoToTensorInfo)(info, &mut tensor))?;
    if tensor.is_null() {
        return Err("onnx output tensor info is missing".into());
    }
    let mut elem_type = 0i32;
    check(api, (api.GetTensorElementType)(tensor, &mut elem_type))?;
    if elem_type != ONNX_FLOAT {
        return Err("onnx output element type is not float32".into());
    }
    let mut rank = 0usize;
    check(api, (api.GetDimensionsCount)(tensor, &mut rank))?;
    if rank == 0 || rank > 8 {
        return Err("onnx output rank is invalid".into());
    }
    let mut dims = vec![0i64; rank];
    check(api, (api.GetDimensions)(tensor, dims.as_mut_ptr(), rank))?;
    let mut count = 1usize;
    for dim in &dims {
        if *dim < 0 {
            return Err("onnx output shape has a negative dimension".into());
        }
        count = count.checked_mul(*dim as usize).ok_or_else(|| "onnx output shape overflows".to_string())?;
    }
    let mut reported = 0usize;
    check(api, (api.GetTensorShapeElementCount)(tensor, &mut reported))?;
    if reported != count || count != expect {
        return Err("onnx output shape does not match the expected buffer".into());
    }
    let shape_ok = match rank {
        1 => cols == 1 && dims[0] == batch as i64,
        2 => dims[0] == batch as i64 && dims[1] == cols as i64,
        _ => false,
    };
    if !shape_ok {
        return Err("onnx output shape does not match the expected buffer".into());
    }
    let bytes = count.checked_mul(std::mem::size_of::<f32>()).ok_or_else(|| "onnx output byte length overflows".to_string())?;
    if bytes != expect_bytes {
        return Err("onnx output byte length does not match the expected buffer".into());
    }
    let mut data = ptr::null_mut();
    check(api, (api.GetTensorMutableData)(value, &mut data))?;
    if data.is_null() && count != 0 {
        return Err("onnx output buffer is missing".into());
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    Ok(std::slice::from_raw_parts(data as *const f32, count).to_vec())
}

fn check(api: &OrtApi, status: *mut OrtStatus) -> Result<(), String> {
    if status.is_null() {
        return Ok(());
    }
    unsafe {
        let msg = (api.GetErrorMessage)(status);
        let text = if msg.is_null() { "onnxruntime error".into() } else { CStr::from_ptr(msg).to_string_lossy().into_owned() };
        (api.ReleaseStatus)(status);
        Err(text)
    }
}

fn api() -> Result<&'static OrtApi, String> {
    let lib = open_library()?;
    unsafe {
        let get: unsafe extern "C" fn() -> *const OrtApiBase = std::mem::transmute(dlsym(lib, "OrtGetApiBase")?);
        let base = get();
        if base.is_null() {
            return Err("OrtGetApiBase returned null".into());
        }
        let api = ((*base).GetApi)(17);
        if api.is_null() {
            return Err("onnxruntime C API 17 is unavailable".into());
        }
        Ok(&*api)
    }
}

fn open_library() -> Result<*mut c_void, String> {
    for candidate in library_candidates() {
        if let Ok(handle) = dlopen(&candidate) {
            return Ok(handle);
        }
    }
    Err("onnxruntime library is missing".into())
}

fn library_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(explicit) = std::env::var("MEMTHENA_ONNXRUNTIME_LIB") {
        if !explicit.is_empty() {
            out.push(PathBuf::from(explicit));
        }
    }
    for name in ["libonnxruntime.so.1", "libonnxruntime.so", "libonnxruntime.dylib"] {
        out.push(PathBuf::from(name));
    }
    if let Some(dir) = python_runtime_dir() {
        for name in ["libonnxruntime.so.1.32.0", "libonnxruntime.so.1", "libonnxruntime.so", "libonnxruntime.dylib"] {
            out.push(dir.join(name));
        }
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("libonnxruntime.so") || name.starts_with("libonnxruntime") && name.ends_with(".dylib") {
                    out.push(entry.path());
                }
            }
        }
    }
    out
}

pub fn s1_runtime_ready() -> bool {
    let python = std::env::var("MEMTHENA_MODEL_PYTHON").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "python3".into());
    Command::new(python)
        .args(["-c", "import onnxruntime, tokenizers"])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

pub fn python_runtime_ready() -> Result<(), String> {
    let python = std::env::var("MEMTHENA_MODEL_PYTHON").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "python3".into());
    let output = Command::new(&python)
        .args(["-c", "import numpy, onnxruntime, tokenizers"])
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        let class = err.lines().rev().find(|l| l.contains("Error") || l.contains("Exception")).unwrap_or("ImportError");
        let name = class.split(':').next().unwrap_or("ImportError").rsplit('.').next().unwrap_or("ImportError");
        Err(name.to_string())
    }
}

fn python_runtime_dir() -> Option<PathBuf> {
    let python = std::env::var("MEMTHENA_MODEL_PYTHON").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "python3".into());
    let output = Command::new(python)
        .args(["-c", "import onnxruntime, pathlib; print(pathlib.Path(onnxruntime.__file__).resolve().parent / 'capi')"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() { None } else { Some(PathBuf::from(path)) }
}

fn dlopen(path: &Path) -> Result<*mut c_void, String> {
    let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    let handle = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW) };
    if handle.is_null() { Err("dlopen failed".into()) } else { Ok(handle) }
}

fn dlsym(handle: *mut c_void, name: &str) -> Result<*mut c_void, String> {
    let c = CString::new(name).unwrap();
    let sym = unsafe { libc::dlsym(handle, c.as_ptr()) };
    if sym.is_null() { Err(format!("missing {name}")) } else { Ok(sym) }
}

pub fn runtime_available() -> bool {
    open_library().is_ok()
}
