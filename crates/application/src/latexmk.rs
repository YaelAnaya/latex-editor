//! The latexmk invocation (TRD §5, ADR-0015): a closed argv and a cleared
//! environment, defined only here. The only Project-derived value is the Main
//! Document's file name, and only one that passes [`check_main_document`]:
//! latexmk hands it to the engine through `sh` inside double quotes, so a
//! backtick, `"` or `\` in it would run a command, and it strips a `./`
//! prefix, so a leading `-` would reach the engine as an option. Nothing else
//! from the Project or the UI reaches argv or the environment.

use crate::ports::ProcessSpec;
use domain::magic::Engine;
use domain::trust::ShellEscape;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Bytes kept per Build: stdout up to this, stderr up to a quarter of it
/// (the supervisor's policy), 20 MiB in all (TRD §5).
pub const MAX_STDOUT_BYTES: usize = 16 * 1024 * 1024;

/// `max_print_line`: TeX wraps log lines at 79 columns by default, which
/// splits `file:line:` messages; a long limit keeps them whole (M0-03).
pub const MAX_PRINT_LINE: &str = "10000";

/// System directories after the TeX bin directory on `PATH`: latexmk is a
/// Perl script (`/usr/bin/perl`) and calls `sh`, `kpsewhich`, the engines,
/// BibTeX/Biber through it.
pub const SYSTEM_PATH: &[&str] = &["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

/// The environment variables a Build may see; everything else is cleared.
pub const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "openout_any",
    "shell_escape",
    "max_print_line",
];

/// A locale every supported system has, so tool messages are stable for the
/// log parser (M4-04) whatever the user's locale.
pub const LANG: &str = if cfg!(target_os = "linux") {
    "C.UTF-8"
} else {
    "en_US.UTF-8"
};

/// What the Build takes from the user's session: `HOME` (TEXMFHOME, font
/// caches such as luaotfload's) and `USER` (latexmk reads it at startup).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostEnv {
    pub home: Option<OsString>,
    pub user: Option<OsString>,
}

impl HostEnv {
    pub fn from_process() -> Self {
        Self {
            home: std::env::var_os("HOME"),
            user: std::env::var_os("USER"),
        }
    }
}

/// What one latexmk run needs. `main` is the Main Document relative to `cwd`
/// (its file name, because `cwd` is its directory), already accepted by
/// [`check_main_document`]; `out_dir` is relative to `cwd`.
#[derive(Debug, Clone, Copy)]
pub struct Invocation<'a> {
    pub texbin: &'a Path,
    pub engine: Engine,
    pub shell_escape: ShellEscape,
    pub main: &'a str,
    pub out_dir: &'a str,
}

/// Why a Main Document can't be passed to latexmk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafeName {
    /// A folder name with a backtick, `$`, `"`, `\` or a control character.
    Folder,
    /// The file name has a character outside the allowlist.
    Character(char),
    /// The file name starts with `-` (the engine would read it as an option).
    LeadingDash,
    /// The file name does not end in `.tex`.
    NotTex,
}

/// Punctuation allowed in a Main Document's file name besides letters, digits
/// and combining marks.
pub const NAME_PUNCTUATION: &[char] = &[' ', '.', '_', '+', '=', ',', '@', '(', ')', '-'];

/// Combining marks (general categories Mn/Mc/Me) that `char::is_alphabetic`
/// does not already cover: the decomposed accents of NFD names (macOS) and
/// their extensions. Kept as explicit blocks: std has no category lookup.
fn combining_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'
        | '\u{0483}'..='\u{0489}'
        | '\u{0591}'..='\u{05BD}'
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}'
        | '\u{3099}'..='\u{309A}'
        | '\u{FE20}'..='\u{FE2F}')
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || combining_mark(c) || NAME_PUNCTUATION.contains(&c)
}

/// A Main Document latexmk can be given safely (TRD §5, M4-03): every folder
/// free of shell-active characters and a file name made only of Unicode
/// letters, digits, combining marks and ` ._+=,@()-`, not starting with `-`,
/// ending in `.tex`. `rel` is a validated Project-relative path.
pub fn check_main_document(rel: &str) -> Result<(), UnsafeName> {
    let (folders, name) = match rel.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, rel),
    };
    if folders.is_some_and(|d| {
        d.chars()
            .any(|c| matches!(c, '`' | '$' | '"' | '\\') || c.is_control())
    }) {
        return Err(UnsafeName::Folder);
    }
    if let Some(c) = name.chars().find(|c| !name_char(*c)) {
        return Err(UnsafeName::Character(c));
    }
    if name.starts_with('-') {
        return Err(UnsafeName::LeadingDash);
    }
    if !name.ends_with(".tex") || name == ".tex" {
        return Err(UnsafeName::NotTex);
    }
    Ok(())
}

/// The closed argv (TRD §5). latexmk 4.88 has no shell-escape switch of its
/// own, so the engine flag goes through `-latexoption=` (every engine).
pub fn args(i: &Invocation) -> Vec<OsString> {
    let engine = match i.engine {
        Engine::Pdflatex => "-pdf",
        Engine::Xelatex => "-xelatex",
        Engine::Lualatex => "-lualatex",
    };
    let shell = match i.shell_escape {
        ShellEscape::Off => "-latexoption=-no-shell-escape",
        ShellEscape::Restricted => "-latexoption=-shell-restricted",
    };
    [
        "-norc".to_owned(),
        engine.to_owned(),
        "-synctex=1".to_owned(),
        "-interaction=nonstopmode".to_owned(),
        "-file-line-error".to_owned(),
        "-halt-on-error".to_owned(),
        format!("-outdir={}", i.out_dir),
        shell.to_owned(),
        "-cd".to_owned(),
        i.main.to_owned(),
    ]
    .into_iter()
    .map(OsString::from)
    .collect()
}

/// `PATH`: the TeX bin directory first, then the system directories.
pub fn path_var(texbin: &Path) -> OsString {
    std::env::join_paths(
        std::iter::once(texbin.to_path_buf()).chain(SYSTEM_PATH.iter().map(PathBuf::from)),
    )
    .unwrap_or_default()
}

/// The whole environment of a Build (nothing is inherited). `openout_any=p`
/// confines TeX writes (and LuaTeX's) to the cwd tree, set explicitly because
/// a user's texmf.cnf may say `a` (ADR-0011).
pub fn env(texbin: &Path, shell_escape: ShellEscape, host: &HostEnv) -> Vec<(String, OsString)> {
    let mut env = vec![("PATH".to_owned(), path_var(texbin))];
    if let Some(home) = &host.home {
        env.push(("HOME".into(), home.clone()));
    }
    if let Some(user) = &host.user {
        env.push(("USER".into(), user.clone()));
    }
    let shell = match shell_escape {
        ShellEscape::Off => "f",
        ShellEscape::Restricted => "p",
    };
    env.extend([
        ("LANG".to_owned(), OsString::from(LANG)),
        ("openout_any".to_owned(), OsString::from("p")),
        ("shell_escape".to_owned(), OsString::from(shell)),
        ("max_print_line".to_owned(), OsString::from(MAX_PRINT_LINE)),
    ]);
    env
}

/// The process to run: latexmk by absolute path in the Main Document's
/// snapshot directory, with the Build's timeout.
pub fn spec(i: &Invocation, cwd: PathBuf, timeout: Duration, host: &HostEnv) -> ProcessSpec {
    ProcessSpec {
        program: i.texbin.join("latexmk"),
        args: args(i),
        env: env(i.texbin, i.shell_escape, host),
        cwd,
        timeout,
        max_output_bytes: MAX_STDOUT_BYTES,
    }
}

/// The command for the app log: no Main Document name and no session values.
pub fn redacted(spec: &ProcessSpec) -> String {
    let mut args: Vec<String> = spec
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(last) = args.last_mut() {
        *last = "<main document>".into();
    }
    let env: Vec<String> = spec
        .env
        .iter()
        .map(|(k, v)| match k.as_str() {
            "HOME" | "USER" => format!("{k}=<redacted>"),
            _ => format!("{k}={}", v.to_string_lossy()),
        })
        .collect();
    format!(
        "{} {} [env: {}]",
        spec.program.display(),
        args.join(" "),
        env.join(" ")
    )
}

/// Helpers latexmk runs on its own (bibliographies, indexes): when one of
/// them fails, the Build names it instead of reporting a generic failure.
pub const HELPERS: &[&str] = &["biber", "bibtex", "bibtex8", "bibtexu", "makeindex"];

/// The helper latexmk reports as failed (`Latexmk: Error return from 'biber …'`), if any.
pub fn failed_helper(output: &str) -> Option<&'static str> {
    output.lines().find_map(|line| {
        let rest = line.split_once("Error return from '")?.1;
        let tool = rest.split([' ', '\'']).next()?;
        HELPERS.iter().copied().find(|h| *h == tool)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[OsString]) -> Vec<String> {
        v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    fn inv(engine: Engine, shell_escape: ShellEscape, main: &str) -> Invocation<'_> {
        Invocation {
            texbin: Path::new("/Library/TeX/texbin"),
            engine,
            shell_escape,
            main,
            out_dir: "_latex-editor-out",
        }
    }

    #[test]
    fn argv_is_closed_for_each_engine() {
        for (engine, flag) in [
            (Engine::Pdflatex, "-pdf"),
            (Engine::Xelatex, "-xelatex"),
            (Engine::Lualatex, "-lualatex"),
        ] {
            assert_eq!(
                strings(&args(&inv(engine, ShellEscape::Off, "main.tex"))),
                [
                    "-norc",
                    flag,
                    "-synctex=1",
                    "-interaction=nonstopmode",
                    "-file-line-error",
                    "-halt-on-error",
                    "-outdir=_latex-editor-out",
                    "-latexoption=-no-shell-escape",
                    "-cd",
                    "main.tex",
                ]
            );
        }
    }

    #[test]
    fn restricted_shell_escape_swaps_only_the_engine_option() {
        let off = strings(&args(&inv(Engine::Lualatex, ShellEscape::Off, "m.tex")));
        let on = strings(&args(&inv(
            Engine::Lualatex,
            ShellEscape::Restricted,
            "m.tex",
        )));
        let diff: Vec<_> = off.iter().zip(&on).filter(|(a, b)| a != b).collect();
        assert_eq!(
            diff,
            [(
                &"-latexoption=-no-shell-escape".to_owned(),
                &"-latexoption=-shell-restricted".to_owned()
            )]
        );
        assert!(
            !on.iter()
                .any(|a| a.contains("-shell-escape") && !a.contains("no-")),
            "full shell-escape never appears"
        );
        let shell = |s| {
            env(Path::new("/t"), s, &HostEnv::default())
                .into_iter()
                .find(|(k, _)| k == "shell_escape")
                .map(|(_, v)| v)
        };
        assert_eq!(shell(ShellEscape::Off), Some("f".into()));
        assert_eq!(shell(ShellEscape::Restricted), Some("p".into()));
    }

    #[test]
    fn the_main_document_stays_one_argument_after_the_fixed_vocabulary() {
        let fixed = strings(&args(&inv(Engine::Pdflatex, ShellEscape::Off, "main.tex")));
        let a = strings(&args(&inv(
            Engine::Pdflatex,
            ShellEscape::Off,
            "mi tésis (v2).tex",
        )));
        assert_eq!(a.last().map(String::as_str), Some("mi tésis (v2).tex"));
        assert_eq!(a[..a.len() - 1], fixed[..fixed.len() - 1]);
        assert_eq!(a.len(), fixed.len());
    }

    #[test]
    fn only_conservative_main_document_names_are_accepted() {
        for ok in [
            "main.tex",
            "mi tésis (v2).tex",
            // NFD: e + U+0301, as macOS spells names.
            "te\u{301}sis.tex",
            "capítulos/sección 1.tex",
            "日本語.tex",
            "a_b+c=d,e@f-g.tex",
            "dir with 'quote'/main.tex",
        ] {
            assert_eq!(check_main_document(ok), Ok(()), "{ok}");
        }
        for (bad, why) in [
            ("b`touch PWNED`.tex", UnsafeName::Character('`')),
            ("a$(touch x).tex", UnsafeName::Character('$')),
            ("c\"; touch x; echo \".tex", UnsafeName::Character('"')),
            ("d;touch x;.tex", UnsafeName::Character(';')),
            ("e&touch x&.tex", UnsafeName::Character('&')),
            ("f'touch x'.tex", UnsafeName::Character('\'')),
            ("g|x.tex", UnsafeName::Character('|')),
            ("j>x.tex", UnsafeName::Character('>')),
            ("50%.tex", UnsafeName::Character('%')),
            ("tab\there.tex", UnsafeName::Character('\t')),
            ("-pdf.tex", UnsafeName::LeadingDash),
            ("--shell-escape.tex", UnsafeName::LeadingDash),
            ("-jobname=pwned.tex", UnsafeName::LeadingDash),
            ("main.TEX", UnsafeName::NotTex),
            ("main.ltx", UnsafeName::NotTex),
            (".tex", UnsafeName::NotTex),
            ("a`b/main.tex", UnsafeName::Folder),
            ("$HOME/main.tex", UnsafeName::Folder),
            ("q\"x/main.tex", UnsafeName::Folder),
        ] {
            assert_eq!(check_main_document(bad), Err(why), "{bad}");
        }
    }

    #[test]
    fn the_environment_is_only_the_allowlist() {
        let host = HostEnv {
            home: Some("/Users/ana".into()),
            user: Some("ana".into()),
        };
        let e = env(Path::new("/opt/tex/bin"), ShellEscape::Off, &host);
        let keys: Vec<&str> = e.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ENV_ALLOWLIST);
        let get = |k: &str| e.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(
            get("PATH"),
            Some("/opt/tex/bin:/usr/bin:/bin:/usr/sbin:/sbin".into())
        );
        assert_eq!(get("openout_any"), Some("p".into()));
        assert_eq!(get("max_print_line"), Some(MAX_PRINT_LINE.into()));
        assert_eq!(get("HOME"), Some("/Users/ana".into()));
        // Without HOME/USER in the session they are simply absent.
        let bare = env(Path::new("/t"), ShellEscape::Off, &HostEnv::default());
        assert!(bare.iter().all(|(k, _)| k != "HOME" && k != "USER"));
    }

    #[test]
    fn the_spec_runs_latexmk_by_absolute_path() {
        let i = inv(Engine::Xelatex, ShellEscape::Restricted, "-x.tex");
        let s = spec(
            &i,
            "/cache/src/thesis".into(),
            Duration::from_secs(120),
            &HostEnv::default(),
        );
        assert_eq!(s.program, Path::new("/Library/TeX/texbin/latexmk"));
        assert!(s.program.is_absolute());
        assert_eq!(s.timeout, Duration::from_secs(120));
        let log = redacted(&s);
        assert!(log.contains("-xelatex") && log.contains("<main document>"));
        assert!(!log.contains("-x.tex"), "{log}");
    }

    #[test]
    fn a_failed_helper_is_named() {
        let biber = "Running 'biber  \"_latex-editor-out/main.bcf\"'\n\
                     ------------\n\
                     Latexmk: Error return from 'biber _latex-editor-out/main'\n";
        assert_eq!(failed_helper(biber), Some("biber"));
        assert_eq!(
            failed_helper("Latexmk: Error return from 'bibtex _latex-editor-out/main'"),
            Some("bibtex")
        );
        assert_eq!(
            failed_helper("./main.tex:3: Undefined control sequence."),
            None
        );
        assert_eq!(failed_helper("Error return from 'pdflatex'"), None);
    }
}
