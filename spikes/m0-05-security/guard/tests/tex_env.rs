//! What TeX code can do with the M0-03 sandbox-less Build: environment leaks
//! through kpathsea and Lua, process spawning and file access from LuaTeX,
//! and whether `lualatex --safer` closes the Lua holes. `PROBE` lines are evidence.

use build_runner::{latexmk_args, latexmk_command, process, Engine, ShellEscape, Toolchain};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SECRET: &str = "ghp_FAKE_TOKEN_0123456789";

fn tc() -> Toolchain {
    Toolchain { texbin: "/Library/TeX/texbin".into(), perl_dir: "/usr/bin".into(), extra_path: vec![] }
}

struct Run {
    output: String,
    log: String,
    ok: bool,
}

/// Runs latexmk with the runner's closed argv and sanitized environment.
/// `extra_env` simulates variables that would leak if the environment were inherited.
async fn run(dir: &Path, engine: Engine, shell: ShellEscape, extra_args: &[&str], extra_env: &[(&str, &str)]) -> Run {
    let mut args: Vec<OsString> = latexmk_args("main.tex", engine, shell, false);
    let main = args.pop().unwrap();
    args.extend(extra_args.iter().map(OsString::from));
    args.push(main);
    let mut cmd = latexmk_command(&tc(), dir, &args, shell);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let (_tx, rx) = tokio::sync::oneshot::channel();
    let o = process::run(cmd, Duration::from_secs(180), rx).await.unwrap();
    let log = std::fs::read_to_string(dir.join("_latex-editor-out/main.log")).unwrap_or_default();
    Run { ok: o.success(), output: o.output, log }
}

fn project(tmp: &Path, name: &str, body: &str) -> PathBuf {
    let dir = tmp.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tex"), body).unwrap();
    dir
}

#[tokio::test]
async fn environment_secrets_do_not_reach_tex() {
    let tmp = tempfile::tempdir().unwrap();
    let kpse = "\\documentclass{article}\\begin{document}\\input{$LEAKME}\\end{document}\n";
    let lua = "\\documentclass{article}\\begin{document}\\directlua{texio.write_nl('ENV[' .. tostring(os.getenv('LEAKME')) .. ']')}x\\end{document}\n";
    for (name, engine, body) in [("kpathsea \\input{$LEAKME}", Engine::Pdflatex, kpse), ("Lua os.getenv", Engine::Lualatex, lua)] {
        let leaked = |r: &Run| r.output.contains(SECRET) || r.log.contains(SECRET);
        let d = project(tmp.path(), &format!("sanitized-{}", engine.as_str()), body);
        let clean = run(&d, engine, ShellEscape::Off, &[], &[]).await;
        let d = project(tmp.path(), &format!("inherited-{}", engine.as_str()), body);
        let dirty = run(&d, engine, ShellEscape::Off, &[], &[("LEAKME", SECRET)]).await;
        println!("PROBE {name}: secret in log/output with sanitized env = {}, if the variable were inherited = {}", leaked(&clean), leaked(&dirty));
        assert!(!leaked(&clean));
        if engine == Engine::Lualatex {
            assert!(leaked(&dirty), "control: Lua reads the environment");
        }
    }
}

#[tokio::test]
async fn lua_cannot_spawn_processes_without_shell_escape() {
    let tmp = tempfile::tempdir().unwrap();
    let body = "\\documentclass{article}\\begin{document}\\directlua{os.execute('touch lua-execute.marker'); local p = io.popen('touch lua-popen.marker'); if p then p:close() end}x\\end{document}\n";
    for shell in [ShellEscape::Off, ShellEscape::Restricted] {
        let d = project(tmp.path(), &format!("spawn-{shell:?}"), body);
        let r = run(&d, Engine::Lualatex, shell, &[], &[]).await;
        let markers: Vec<_> = ["lua-execute.marker", "lua-popen.marker"].iter().filter(|m| d.join(m).exists() || d.join("_latex-editor-out").join(m).exists()).collect();
        println!("PROBE Lua os.execute/io.popen with shell-escape {shell:?}: build ok={} markers={markers:?}", r.ok);
        assert!(markers.is_empty(), "{shell:?}: Lua spawned a process");
    }
}

/// LuaTeX applies openout_any to Lua file operations. The runner sets
/// `openout_any=p` explicitly; the control run with `a` (what a user's
/// texmf.cnf could set) shows what that line prevents.
#[tokio::test]
async fn lua_file_operations_outside_the_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    let o = outside.display().to_string();
    let body = format!(
        "\\documentclass{{article}}\\begin{{document}}\\directlua{{\
local f = io.open('{o}/lua-abs.txt', 'w') if f then f:write('x') f:close() end \
local g = io.open('../outside/lua-rel.txt', 'w') if g then g:write('x') g:close() end \
os.remove('{o}/victim.txt') \
os.rename('{o}/rename-me.txt', '{o}/renamed.txt') \
lfs.mkdir('{o}/newdir') \
lfs.rmdir('{o}/rmme') \
lfs.touch('{o}/touch-me.txt', 0, 0) \
local r = io.open('{o}/readable.txt', 'r') texio.write_nl('READ-OUTSIDE ' .. tostring(r and r:read('a')))}}x\\end{{document}}\n");
    for (label, env) in [("openout_any=p (runner)", vec![]), ("openout_any=a (control)", vec![("openout_any", "a")])] {
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(outside.join("rmme")).unwrap();
        for f in ["victim.txt", "rename-me.txt", "touch-me.txt"] {
            std::fs::write(outside.join(f), "x").unwrap();
        }
        std::fs::write(outside.join("readable.txt"), "OUTSIDE-TEXT").unwrap();
        let d = project(tmp.path(), &format!("io-{}", &label[12..13]), &body);
        let r = run(&d, Engine::Lualatex, ShellEscape::Off, &[], &env).await;
        let touched = std::fs::metadata(outside.join("touch-me.txt")).map(|m| m.modified().unwrap() == std::time::UNIX_EPOCH).unwrap_or(false);
        let effects = [
            ("io.open w abs", outside.join("lua-abs.txt").exists()),
            ("io.open w ../", outside.join("lua-rel.txt").exists()),
            ("os.remove", !outside.join("victim.txt").exists()),
            ("os.rename", outside.join("renamed.txt").exists()),
            ("lfs.mkdir", outside.join("newdir").exists()),
            ("lfs.rmdir", !outside.join("rmme").exists()),
            ("lfs.touch", touched),
        ];
        let done: Vec<_> = effects.iter().filter(|(_, e)| *e).map(|(n, _)| *n).collect();
        let read = r.log.contains("READ-OUTSIDE OUTSIDE-TEXT");
        println!("PROBE Lua outside the snapshot, {label}: build ok={} effects={done:?} read outside={read}", r.ok);
        if label.contains("runner") {
            assert!(done.is_empty(), "Lua modified files outside the snapshot: {done:?}");
        }
    }
}

/// `lualatex --safer` would disable Lua's dangerous functions, but luaotfload
/// (loaded by every LuaLaTeX document) refuses to run under it.
#[tokio::test]
async fn safer_breaks_luaotfload() {
    let tmp = tempfile::tempdir().unwrap();
    let d = project(tmp.path(), "safer", "\\documentclass{article}\\begin{document}x\\end{document}\n");
    let r = run(&d, Engine::Lualatex, ShellEscape::Off, &["-lualatex=lualatex --safer %O %S"], &[]).await;
    let refused = r.log.contains("luaotfload can't run with option --safer");
    println!("PROBE lualatex --safer on a minimal document: luaotfload refuses = {refused}");
    assert!(refused);
}
