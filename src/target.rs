use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    LbcVm,
    WindowsX64Msvc,
    LinuxX64Gnu,
    MacosArm64,
    MacosX64,
}

impl Target {
    pub fn host() -> Self {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Target::WindowsX64Msvc
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            Target::LinuxX64Gnu
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Target::MacosArm64
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            Target::MacosX64
        }
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
        )))]
        {
            Target::LbcVm
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input {
            "lbc-vm" | "lbc" => Ok(Target::LbcVm),
            "x86_64-pc-windows-msvc" | "windows" => Ok(Target::WindowsX64Msvc),
            "x86_64-unknown-linux-gnu" | "linux" => Ok(Target::LinuxX64Gnu),
            "aarch64-apple-darwin" | "macos-arm64" => Ok(Target::MacosArm64),
            "x86_64-apple-darwin" | "macos-x64" => Ok(Target::MacosX64),
            other => Err(format!(
                "Unknown target '{}'. Run 'likha target list' to see supported targets.",
                other
            )),
        }
    }

    pub fn all() -> &'static [Target] {
        &[
            Target::LbcVm,
            Target::WindowsX64Msvc,
            Target::LinuxX64Gnu,
            Target::MacosArm64,
            Target::MacosX64,
        ]
    }

    pub fn triple(self) -> &'static str {
        match self {
            Target::LbcVm => "lbc-vm",
            Target::WindowsX64Msvc => "x86_64-pc-windows-msvc",
            Target::LinuxX64Gnu => "x86_64-unknown-linux-gnu",
            Target::MacosArm64 => "aarch64-apple-darwin",
            Target::MacosX64 => "x86_64-apple-darwin",
        }
    }

    pub fn exe_extension(self) -> &'static str {
        match self {
            Target::WindowsX64Msvc => "exe",
            Target::LbcVm => "lbc",
            Target::LinuxX64Gnu | Target::MacosArm64 | Target::MacosX64 => "",
        }
    }

    pub fn llvm_datalayout(self) -> &'static str {
        match self {
            Target::WindowsX64Msvc => {
                "e-m:w-p270:32:32-p271:32:32-p272:64:64-i64:64-f80:128-n8:16:32:64-S128"
            }
            Target::LinuxX64Gnu | Target::LbcVm => {
                "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-f80:128-n8:16:32:64-S128"
            }
            Target::MacosArm64 => {
                "e-m:o-i64:64-i128:128-n32:64-S128"
            }
            Target::MacosX64 => {
                "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-f80:128-n8:16:32:64-S128"
            }
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Target::LbcVm => "Portable Likha bytecode (.lbc)",
            Target::WindowsX64Msvc => "Windows x64 PE executable (.exe) & LLVM IR",
            Target::LinuxX64Gnu => "Linux x64 ELF executable & LLVM IR",
            Target::MacosArm64 => "macOS Apple Silicon Mach-O executable & LLVM IR",
            Target::MacosX64 => "macOS Intel Mach-O executable & LLVM IR",
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.triple())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmitKind {
    Lbc,
    Exe,
    LlvmIr,
    LlvmExe,
}

impl EmitKind {
    pub fn parse(input: &str) -> Result<Self, String> {
        match input {
            "lbc" | "bytecode" => Ok(EmitKind::Lbc),
            "exe" | "native" => Ok(EmitKind::Exe),
            "ll" | "llvm" | "llvm-ir" => Ok(EmitKind::LlvmIr),
            "llvm-exe" => Ok(EmitKind::LlvmExe),
            other => Err(format!(
                "Unknown emit kind '{}'. Expected one of: lbc, exe, ll, llvm-exe.",
                other
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_targets_and_emit_kinds() {
        assert_eq!(
            Target::parse("x86_64-pc-windows-msvc").unwrap(),
            Target::WindowsX64Msvc
        );
        assert_eq!(
            Target::parse("x86_64-unknown-linux-gnu").unwrap(),
            Target::LinuxX64Gnu
        );
        assert_eq!(
            Target::parse("aarch64-apple-darwin").unwrap(),
            Target::MacosArm64
        );
        assert_eq!(Target::parse("lbc-vm").unwrap(), Target::LbcVm);
        assert!(Target::parse("unknown-target").is_err());

        assert_eq!(EmitKind::parse("lbc").unwrap(), EmitKind::Lbc);
        assert_eq!(EmitKind::parse("exe").unwrap(), EmitKind::Exe);
        assert_eq!(EmitKind::parse("ll").unwrap(), EmitKind::LlvmIr);
        assert_eq!(EmitKind::parse("llvm-exe").unwrap(), EmitKind::LlvmExe);
        assert!(EmitKind::parse("wasm").is_err());
    }
}
