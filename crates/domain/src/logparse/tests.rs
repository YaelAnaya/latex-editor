use super::*;

/// Recorded engine logs (tests/fixtures/logs, see its README).
fn recorded(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/logs")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn paths(main: &str, entries: &[&str]) -> SnapshotPaths {
    SnapshotPaths::new(
        vec!["/cache/projects/p/main/k/src".into()],
        main,
        entries.iter().map(|e| (*e).to_owned()),
    )
}

fn at(path: &str, line: u32, accuracy: Accuracy) -> Option<Location> {
    Some(Location {
        path: path.into(),
        line,
        accuracy,
    })
}

fn errors(d: &[Diagnostic]) -> Vec<&Diagnostic> {
    d.iter().filter(|d| d.severity == Severity::Error).collect()
}

#[test]
fn file_line_error_is_located_through_the_manifest_and_its_fatal_echo_merged() {
    let p = paths("main.tex", &["main.tex", "chapters/broken.tex"]);
    let d = parse(&unwrap_log(&recorded("file-line-error.log"), 10_000), &p);
    assert_eq!(
        d,
        vec![Diagnostic {
            severity: Severity::Error,
            message: "Undefined control sequence.".into(),
            context: Some("l.3 ... an undefined macro: \\thisMacroDoesNotExist".into()),
            location: at("chapters/broken.tex", 3, Accuracy::Exact),
            line: Some(3),
        }],
        "the `==> Fatal error occurred` on the same line is merged"
    );
}

#[test]
fn a_missing_input_stays_unlocated_and_its_emergency_stop_is_merged() {
    // M0-03 finding 7: `! LaTeX Error: File … not found.` names no file; the
    // `./main.tex:4: Emergency stop.` after it is the same error.
    let p = paths("thesis/main.tex", &["thesis/main.tex"]);
    let d = parse(&unwrap_log(&recorded("missing-input.log"), 10_000), &p);
    assert_eq!(
        d,
        vec![Diagnostic {
            severity: Severity::Error,
            message: "LaTeX Error: File `chapters/missing.tex' not found.".into(),
            context: Some("l.4 \\input{chapters/missing}".into()),
            location: None,
            line: Some(4),
        }]
    );
}

#[test]
fn a_classic_bang_block_keeps_its_l_n_context_without_inventing_a_file() {
    let p = paths("main.tex", &["main.tex", "chapters/broken.tex"]);
    let d = parse(&unwrap_log(&recorded("classic.log"), 10_000), &p);
    assert_eq!(
        errors(&d),
        vec![&Diagnostic {
            severity: Severity::Error,
            message: "Undefined control sequence.".into(),
            context: Some("l.3 ... an undefined macro: \\thisMacroDoesNotExist".into()),
            location: None,
            line: Some(3),
        }]
    );
}

#[test]
fn warnings_use_the_file_stack_across_files_and_directories() {
    // Main Document in a subdirectory: `./main.tex` is `thesis/main.tex`,
    // `../shared/macros.tex` is `shared/macros.tex`.
    let p = paths(
        "thesis/main.tex",
        &[
            "thesis/main.tex",
            "thesis/chapters/intro.tex",
            "shared/macros.tex",
        ],
    );
    let d = parse(
        &unwrap_log(&recorded("warnings-multi-file.log"), 10_000),
        &p,
    );
    let shown: Vec<(&str, Option<(&str, u32)>)> = d
        .iter()
        .map(|d| {
            (
                d.message.as_str(),
                d.location.as_ref().map(|l| (l.path.as_str(), l.line)),
            )
        })
        .collect();
    assert_eq!(
        shown,
        vec![
            (
                "LaTeX Warning: Reference `sec:nowhere' on page 1 undefined on input line 5.",
                Some(("thesis/main.tex", 5))
            ),
            (
                "LaTeX Warning: Citation `nokey' on page 1 undefined on input line 5.",
                Some(("thesis/main.tex", 5))
            ),
            (
                "Package mypkg Warning: Something odd here spanning two lines on input line 3.",
                Some(("thesis/chapters/intro.tex", 3))
            ),
            ("LaTeX Warning: There were undefined references.", None),
        ]
    );
    assert!(d.iter().all(|d| d.severity == Severity::Warning));
    assert!(
        d.iter()
            .filter_map(|d| d.location.as_ref())
            .all(|l| l.accuracy == Accuracy::Approximate),
        "file-stack locations are labeled approximate"
    );
}

#[test]
fn pdflatex_wrapping_at_79_bytes_is_undone_before_parsing() {
    let file =
        "capítulos/sección-con-un-nombre-bastante-largo-para-envolver/introducción-ñandú.tex";
    let p = paths("main.tex", &["main.tex", file]);
    let bytes = recorded("wrapped-pdflatex-79.log");
    let d = parse(&unwrap_log(&bytes, 79), &p);
    assert_eq!(
        d.iter()
            .map(|d| (
                d.severity,
                d.message.as_str(),
                d.location.clone(),
                d.context.as_deref()
            ))
            .collect::<Vec<_>>(),
        vec![
            (
                Severity::Warning,
                "Package acentos Warning: Revisa la sección «Introducción» del capítulo dos, que tiene una referencia rota on input line 2.",
                at(file, 2, Accuracy::Approximate),
                None
            ),
            (
                Severity::Error,
                "Undefined control sequence.",
                at(file, 3, Accuracy::Exact),
                Some("l.3 \\noExiste")
            ),
        ]
    );
    // Without undoing the wrap the path is cut and nothing can be located.
    let raw = parse(&unwrap_log(&bytes, 0), &p);
    assert!(raw.iter().all(|d| d.location.is_none()), "{raw:#?}");
}

#[test]
fn xelatex_wrapping_by_characters_and_unquoted_names_with_spaces() {
    let file =
        "capítulos con espacios largos/subcarpeta-de-nombre-muy-largo/sección-introducción.tex";
    let p = paths("main.tex", &["main.tex", file]);
    let d = parse(&unwrap_log(&recorded("wrapped-xelatex-79.log"), 79), &p);
    let warning = d
        .iter()
        .find(|d| d.message.contains("ünïcödé"))
        .expect("the package warning");
    assert_eq!(
        warning.message,
        "Package ünïcödé Warning: Aviso con acentos: canción y año on input line 3."
    );
    assert_eq!(warning.location, at(file, 3, Accuracy::Approximate));
    assert_eq!(
        errors(&d),
        vec![&Diagnostic {
            severity: Severity::Error,
            message: "Undefined control sequence.".into(),
            context: Some("l.4 Otra línea: \\comandoInexistenteConAcentoÑ".into()),
            location: at(file, 4, Accuracy::Exact),
            line: Some(4),
        }]
    );
}

#[test]
fn unwrapping_joins_a_multibyte_character_split_by_the_wrap() {
    // pdfTeX counts bytes: a 10-byte limit splits "ñ" (C3 B1) across lines.
    let bytes = b"123456789\xC3\n\xB1end\nnext\n";
    assert_eq!(unwrap_log(bytes, 10), "123456789ñend\nnext\n");
    // XeTeX counts characters: 10 characters, 11 bytes.
    assert_eq!(
        unwrap_log("ñ123456789\nX\n".as_bytes(), 10),
        "ñ123456789X\n"
    );
    // A console encoding that isn't UTF-8 is replaced, not fatal.
    assert_eq!(unwrap_log(b"caf\xE9\r\nok", 0), "caf\u{FFFD}\nok");
}

#[test]
fn paths_outside_the_project_or_the_manifest_are_never_locations() {
    let p = paths("thesis/main.tex", &["thesis/main.tex", "thesis/ch/a.tex"]);
    assert_eq!(p.resolve("./main.tex").as_deref(), Some("thesis/main.tex"));
    assert_eq!(p.resolve("ch/a").as_deref(), Some("thesis/ch/a.tex"));
    assert_eq!(
        p.resolve("/cache/projects/p/main/k/src/thesis/ch/a.tex")
            .as_deref(),
        Some("thesis/ch/a.tex"),
        "absolute paths inside the snapshot"
    );
    assert_eq!(p.resolve("./CH/A.tex").as_deref(), Some("thesis/ch/a.tex"));
    assert_eq!(p.resolve("../../etc/passwd"), None, "escapes the Project");
    assert_eq!(
        p.resolve("/cache/projects/p/main/k/srcx/thesis/main.tex"),
        None
    );
    assert_eq!(
        p.resolve("/usr/local/texlive/2026/texmf-dist/tex/latex/base/article.cls"),
        None
    );
    assert_eq!(p.resolve("./_latex-editor-out/main.aux"), None);
    assert_eq!(p.resolve("ch/missing.tex"), None);

    let log = "\
(./main.tex
/usr/local/texlive/2026/texmf-dist/tex/latex/foo/foo.sty:12: Package foo Error: Bad option.
(foo)                Use another one.
l.12 \\foo@bad

";
    let d = parse(log, &p);
    assert_eq!(
        d,
        vec![Diagnostic {
            severity: Severity::Error,
            message: "Package foo Error: Bad option. Use another one.".into(),
            context: Some("l.12 \\foo@bad".into()),
            location: None,
            line: Some(12),
        }],
        "an error in a package outside the Project stays unlocated"
    );
}

#[test]
fn an_unbalanced_file_stack_stops_locating_warnings() {
    let p = paths("main.tex", &["main.tex", "a.tex"]);
    let log = "\
(./main.tex (./a.tex
LaTeX Warning: In a on input line 2.

)
LaTeX Warning: In main on input line 9.

) )
LaTeX Warning: After a stray parenthesis on input line 4.

";
    let d = parse(log, &p);
    let at_: Vec<Option<(String, u32)>> = d
        .iter()
        .map(|d| d.location.clone().map(|l| (l.path, l.line)))
        .collect();
    assert_eq!(
        at_,
        vec![
            Some(("a.tex".into(), 2)),
            Some(("main.tex".into(), 9)),
            None
        ]
    );
    // Parentheses in text (balanced) and in quoted document text don't count.
    let log = "\
(./main.tex (see the transcript file)
Overfull \\hbox (1.0pt too wide) in paragraph at lines 3--4
\\OT1/cmr/m/n/10 an open paren ( in the text
 []

Missing character: There is no ( in font cmr10!
LaTeX Warning: Still main on input line 7.

";
    let d = parse(log, &p);
    assert_eq!(
        d[0].location,
        at("main.tex", 7, Accuracy::Approximate),
        "{d:#?}"
    );
}

fn shown(d: &[Diagnostic]) -> Vec<(&str, Option<(&str, u32)>)> {
    d.iter()
        .map(|d| {
            (
                d.message.as_str(),
                d.location.as_ref().map(|l| (l.path.as_str(), l.line)),
            )
        })
        .collect()
}

#[test]
fn only_echoes_and_repeats_merge_distinct_same_line_errors_stay_apart() {
    let p = paths("main.tex", &["main.tex", "b.tex"]);
    let log = "\
./main.tex:5: Missing $ inserted.
l.5 a_b

./main.tex:5: Extra }, or forgotten $.
l.5 a_b}

./b.tex:5: Undefined control sequence.
l.5 \\x

./main.tex:9: Undefined control sequence.
l.9 \\y

./main.tex:9: Undefined control sequence.
l.9 \\y

! Missing $ inserted.
l.9 \\y

! Emergency stop.
<*> main.tex
";
    let d = parse(log, &p);
    assert_eq!(
        shown(&d),
        vec![
            ("Missing $ inserted.", Some(("main.tex", 5))),
            ("Extra }, or forgotten $.", Some(("main.tex", 5))),
            ("Undefined control sequence.", Some(("b.tex", 5))),
            ("Undefined control sequence.", Some(("main.tex", 9))),
            // Unlocated on the same line, but a different error: kept.
            ("Missing $ inserted.", None),
        ],
        "the repeat on line 9 and the Emergency stop are merged"
    );
    // Alone, a consequence message is still shown: it's the only signal.
    let d = parse("! Emergency stop.\n<*> main.tex\n", &p);
    assert_eq!(shown(&d), vec![("Emergency stop.", None)]);
}

#[test]
fn bounded_count_errors_first_and_message_and_context_length() {
    let p = paths("main.tex", &["main.tex"]);
    // A flood of warnings, then the error that matters.
    let mut log = String::from("(./main.tex\n");
    for n in 0..(MAX_DIAGNOSTICS + 500) {
        log.push_str(&format!("LaTeX Warning: W{n} on input line {n}.\n\n"));
    }
    log.push_str("./main.tex:3: Undefined control sequence.\nl.3 \\foo\n\n");
    let d = parse(&log, &p);
    assert_eq!(d.len(), MAX_DIAGNOSTICS);
    assert_eq!(
        d.iter().filter(|d| d.severity == Severity::Error).count(),
        1,
        "the error is kept"
    );
    assert_eq!(
        d.last().map(|d| d.message.as_str()),
        Some("Undefined control sequence.")
    );
    assert_eq!(
        d[0].message, "LaTeX Warning: W0 on input line 0.",
        "earliest warnings first"
    );

    let long = parse(
        &format!(
            "LaTeX Warning: {}\n\n./main.tex:1: Bad.\nl.1 {}\n",
            "x".repeat(MAX_MESSAGE_CHARS * 2),
            "y".repeat(MAX_CONTEXT_CHARS * 4)
        ),
        &p,
    );
    assert_eq!(long[0].message.chars().count(), MAX_MESSAGE_CHARS + 1);
    assert_eq!(
        long[1].context.as_ref().map(|c| c.chars().count()),
        Some(MAX_CONTEXT_CHARS + 1)
    );
}

/// Hostile logs: one logical line of 80,000 words after a file open, a 1 MB
/// line of parentheses, an unterminated quote, many file opens. Each parses
/// well within the budget (it took seconds to minutes before the bounds).
#[test]
fn hostile_long_lines_parse_in_bounded_time() {
    let p = paths("main.tex", &["main.tex", "a.tex"]);
    let budget = std::time::Duration::from_secs(2);
    let cases = [
        format!(
            "(./a.tex{}\nLaTeX Warning: W on input line 1.\n",
            " w".repeat(80_000)
        ),
        format!("(./a.tex {}\n", "(x ".repeat(350_000)),
        format!("(\"{}\n", "q ".repeat(500_000)),
        format!("{}\n", "(./a.tex ".repeat(120_000)),
        "(./a.tex w w w w w w w w w w w w w w w w\n".repeat(200_000),
    ];
    for log in &cases {
        let started = std::time::Instant::now();
        let d = parse(log, &p);
        assert!(
            started.elapsed() < budget,
            "{:?} for {} bytes",
            started.elapsed(),
            log.len()
        );
        assert!(d.len() <= MAX_DIAGNOSTICS);
    }
    // A name with spaces that fits the bounds is still found.
    let p = paths("main.tex", &["main.tex", "my chapter one.tex"]);
    let d = parse(
        "(./my chapter one.tex\nLaTeX Warning: W on input line 2.\n",
        &p,
    );
    assert_eq!(
        shown(&d),
        vec![(
            "LaTeX Warning: W on input line 2.",
            Some(("my chapter one.tex", 2))
        )]
    );
}
