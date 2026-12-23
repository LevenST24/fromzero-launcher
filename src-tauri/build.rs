fn main() {
    tauri_build::build();
    glass_shaders::precompile();
}

/// The native glass's shaders (src/native_glass.rs), compiled here rather
/// than at every start, where compiling them took about half a second. Same
/// compiler (the system's d3dcompiler_47.dll), same sources, same options as
/// `native_glass::compile`. native_glass.rs uses this code only if it was
/// compiled from its own sources, and compiles the shaders itself where the
/// build could not.
mod glass_shaders {
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};

    /// The shader sources: raw string constants of native_glass.rs.
    const SOURCES: [&str; 3] = ["SHADER", "MOTION_SHADER", "COMPARE_SHADER"];

    /// What `native_glass::compiled` compiles (source, entry point, target),
    /// in the order of `PRECOMPILED_CODE`.
    const ENTRIES: [(&str, &str, &str); 10] = [
        ("SHADER", "VSMain", "vs_4_0"),
        ("SHADER", "PSMain", "ps_4_0"),
        ("COMPARE_SHADER", "PSCompare", "ps_4_0"),
        ("SHADER", "PSTone", "ps_4_0"),
        ("MOTION_SHADER", "PSCoarsePart", "ps_4_0"),
        ("MOTION_SHADER", "PSCoarseSum", "ps_4_0"),
        ("MOTION_SHADER", "PSFinePart", "ps_4_0"),
        ("MOTION_SHADER", "PSFineSum", "ps_4_0"),
        ("MOTION_SHADER", "PSPick", "ps_4_0"),
        ("MOTION_SHADER", "PSGate", "ps_4_0"),
    ];

    /// Writes OUT_DIR/glass_shaders.rs: PRECOMPILED_FROM (the sources as read
    /// here) and PRECOMPILED_CODE, or None for both.
    pub fn precompile() {
        println!("cargo:rerun-if-changed=src/native_glass.rs");
        let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
        let rs = compile_all(&out).unwrap_or_else(|why| {
            let why = why.replace(['\r', '\n'], " ");
            println!(
                "cargo:warning=glass shaders not precompiled ({why}): the launcher compiles them at start"
            );
            "const PRECOMPILED_FROM: Option<[&str; 3]> = None;\n\
             const PRECOMPILED_CODE: Option<[&[u8]; 10]> = None;\n"
                .to_string()
        });
        std::fs::write(out.join("glass_shaders.rs"), rs).expect("write glass_shaders.rs");
    }

    fn compile_all(out: &Path) -> Result<String, String> {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
            return Err("not a Windows target".into());
        }
        let dir = std::env::var_os("CARGO_MANIFEST_DIR").ok_or("no CARGO_MANIFEST_DIR")?;
        let path = Path::new(&dir).join("src").join("native_glass.rs");
        // rustc reads every CR LF of a source file as LF, in raw strings too
        // (a Windows checkout has CR LF).
        let file = std::fs::read_to_string(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .replace("\r\n", "\n");

        let mut rs = String::from("const PRECOMPILED_FROM: Option<[&str; 3]> = Some([\n");
        let mut sources = Vec::new();
        for name in SOURCES {
            let text = raw_string_const(&file, name).ok_or_else(|| {
                format!("no `const {name}: &str = r#\"...\"#;` in native_glass.rs")
            })?;
            write_out(out, &format!("{name}.hlsl"), text.as_bytes())?;
            let _ = writeln!(
                rs,
                "    include_str!(concat!(env!(\"OUT_DIR\"), \"/{name}.hlsl\")),"
            );
            sources.push((name, text));
        }
        rs.push_str("]);\nconst PRECOMPILED_CODE: Option<[&[u8]; 10]> = Some([\n");
        for (source, entry, target) in ENTRIES {
            let (_, text) = sources
                .iter()
                .find(|(name, _)| *name == source)
                .expect("a listed source");
            let code = compile(text, entry, target)?;
            write_out(out, &format!("{entry}.dxbc"), &code)?;
            let _ = writeln!(
                rs,
                "    include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{entry}.dxbc\")),"
            );
        }
        rs.push_str("]);\n");
        Ok(rs)
    }

    /// The text of `const NAME: &str = r#"..."#;` in `file`: everything up to
    /// the first `"#`, where rustc ends that raw string too.
    fn raw_string_const<'a>(file: &'a str, name: &str) -> Option<&'a str> {
        let head = format!("\nconst {name}: &str = r#\"");
        let start = file.find(&head)? + head.len();
        let len = file[start..].find("\"#")?;
        Some(&file[start..start + len])
    }

    fn write_out(out: &Path, name: &str, data: &[u8]) -> Result<(), String> {
        std::fs::write(out.join(name), data).map_err(|e| format!("{name}: {e}"))
    }

    /// D3DCompile, called the way `native_glass::compile` calls it.
    #[cfg(windows)]
    fn compile(src: &str, entry: &str, target: &str) -> Result<Vec<u8>, String> {
        use windows::core::PCSTR;
        use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
        use windows::Win32::Graphics::Direct3D::ID3DBlob;

        let bytes = |blob: &ID3DBlob| unsafe {
            std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
                .to_vec()
        };
        let entry_c = std::ffi::CString::new(entry).map_err(|e| e.to_string())?;
        let target_c = std::ffi::CString::new(target).map_err(|e| e.to_string())?;
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        let result = unsafe {
            D3DCompile(
                src.as_ptr() as *const _,
                src.len(),
                PCSTR::null(),
                None,
                None,
                PCSTR(entry_c.as_ptr().cast()),
                PCSTR(target_c.as_ptr().cast()),
                D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        match (result, code) {
            (Ok(()), Some(code)) => Ok(bytes(&code)),
            (result, _) => {
                let log = errors
                    .map(|e| String::from_utf8_lossy(&bytes(&e)).into_owned())
                    .unwrap_or_default();
                Err(format!("{entry}: {result:?} {log}"))
            }
        }
    }

    #[cfg(not(windows))]
    fn compile(_src: &str, _entry: &str, _target: &str) -> Result<Vec<u8>, String> {
        Err("the shader compiler needs a Windows build machine".into())
    }
}
