//! Round-trip, edit and ground-truth tests for the conservative BibTeX parser.

use bibspan::*;
use std::path::Path;
use std::process::Command;

/// Tricky but valid BibTeX (BibTeX itself accepts every entry).
const TRICKY: &str = r#"This is junk before the first entry. BibTeX ignores it.
Contact: someone at example dot org (no at-sign here: BibTeX would start a command at it).

@string{acm = "ACM"}
@STRING( pub = {Addison-Wesley} )
@preamble{ "\newcommand{\noopsort}[1]{} " # "\providecommand{\url}[1]{#1}" }

@comment{ jabref-meta: databaseType:bibtex; {nested {braces}} }
@Comment this one has no braces and the rest of the line is junk

@Article{knuth1984,
  author    = {Donald E. Knuth},
  title     = {Literate Programming},
  journal   = {The Computer Journal},
  year      = 1984,
  volume    = "27",
  number    = {2},
  pages     = {97--111},
  month     = may,
  publisher = pub,
}

@book{texbook,
  title = {The {\TeX}book {with {deeply {nested}} braces}},
  author = "Knuth, Donald E. and {Barnes and Noble}",
  note = "A {"}quoted{"} word, {nested {x}} and an @ sign",
  year = "19" # "84",
  x-custom-field = {kept as is},
  publisher = acm # { Press}
}

Some junk between entries, with a stray } and { in it.

@software{ripgrep2024,
  title = {ripgrep},
  url = {https://github.com/BurntSushi/ripgrep},
  email = {someone@example.org},
  howpublished = {\url{https://example.org/~user/a_b%20c}}
}

@dataset(doi:10.1000/xyz-2020,
  title = {A dataset with a paren delimiter},
  year = {2020}
)

@misc{lonely}

@inproceedings{müller2020,
  title = {Über café — 日本語 and emoji 😀},
  booktitle = {Proceedings of the Ünïcödé Conference},
  year = {2020},
  unknownfield = {unknown fields are preserved},
}

% @misc{commented, title = {BibTeX has no % comments outside entries}}

@MISC{trailing,title={No spaces at all},year=2021,}
"#;

/// A file with a broken entry in the middle.
const BROKEN: &str = "@article{ok1,\n  title = {First}\n}\n\n@article{broken,\n  title = {Unclosed brace,\n  year = 2020\n}\n\n@article{ok2,\n  title = {Second}\n}\n";

fn crlf(s: &str) -> String {
    s.replace('\n', "\r\n")
}

fn tiles(src: &str, bib: &Bib) {
    let mut cur = 0;
    let mut joined = String::new();
    for it in &bib.items {
        assert_eq!(it.span.start, cur, "items must be contiguous: {:?}", it);
        joined.push_str(&src[it.span.clone()]);
        cur = it.span.end;
    }
    assert_eq!(cur, src.len());
    assert_eq!(joined, src, "concatenated item spans reproduce the input byte for byte");
}

const KEYS: [&str; 7] = ["knuth1984", "texbook", "ripgrep2024", "doi:10.1000/xyz-2020", "lonely", "müller2020", "commented"];

fn all_keys() -> Vec<&'static str> {
    let mut k = KEYS.to_vec();
    k.push("trailing");
    k
}

#[test]
fn lossless_tiling_lf_crlf_bom_and_degenerate_inputs() {
    for src in [
        TRICKY.to_string(),
        crlf(TRICKY),
        format!("\u{feff}{TRICKY}"),
        BROKEN.to_string(),
        String::new(),
        "just junk, no entries".into(),
        "@".into(),
        "@@@ {".into(),
        "@article{".into(),
        "}}}{{{".into(),
    ] {
        let bib = parse(&src);
        tiles(&src, &bib);
    }
}

#[test]
fn no_entry_is_lost_and_kinds_are_recognized() {
    for src in [TRICKY.to_string(), crlf(TRICKY)] {
        let bib = parse(&src);
        assert_eq!(bib.keys(&src), all_keys());
        assert_eq!(bib.errors().count(), 0, "{:?}", bib.errors().collect::<Vec<_>>());
        let kinds = |k| bib.items.iter().filter(|i| i.kind == k).count();
        assert_eq!(kinds(ItemKind::StringDef), 2);
        assert_eq!(kinds(ItemKind::Preamble), 1);
        assert_eq!(kinds(ItemKind::Comment), 2);
        let types: Vec<&str> = bib.entries().map(|e| &src[e.ty.clone().unwrap()]).collect();
        assert_eq!(types, ["Article", "book", "software", "dataset", "misc", "inproceedings", "misc", "MISC"]);
    }
}

#[test]
fn values_unknown_fields_and_resolution() {
    let src = TRICKY;
    let bib = parse(src);
    let book = bib.entry(src, "texbook").unwrap();
    let names: Vec<&str> = book.fields.iter().map(|f| &src[f.name.clone()]).collect();
    assert_eq!(names, ["title", "author", "note", "year", "x-custom-field", "publisher"]);
    let raw = |e: &Item, n: &str| &src[e.fields.iter().find(|f| &src[f.name.clone()] == n).unwrap().value.span.clone()];
    assert_eq!(raw(book, "title"), "{The {\\TeX}book {with {deeply {nested}} braces}}");
    assert_eq!(raw(book, "note"), "\"A {\"}quoted{\"} word, {nested {x}} and an @ sign\"");
    assert_eq!(raw(book, "year"), "\"19\" # \"84\"");
    let field = |e: &Item, n: &str| e.fields.iter().find(|f| &src[f.name.clone()] == n).unwrap().value.clone();
    assert_eq!(bib.resolve(src, &field(book, "year")).as_deref(), Some("1984"));
    assert_eq!(bib.resolve(src, &field(book, "publisher")).as_deref(), Some("ACM Press"));
    let knuth = bib.entry(src, "knuth1984").unwrap();
    assert_eq!(bib.resolve(src, &field(knuth, "month")).as_deref(), Some("May"));
    assert_eq!(bib.resolve(src, &field(knuth, "publisher")).as_deref(), Some("Addison-Wesley"));
    assert_eq!(bib.resolve(src, &field(knuth, "year")).as_deref(), Some("1984"));
    let m = bib.entry(src, "müller2020").unwrap();
    assert_eq!(bib.resolve(src, &field(m, "title")).as_deref(), Some("Über café — 日本語 and emoji 😀"));
    assert!(bib.entry(src, "lonely").unwrap().fields.is_empty());
}

#[test]
fn broken_entry_is_kept_verbatim_and_parsing_recovers() {
    let bib = parse(BROKEN);
    tiles(BROKEN, &bib);
    assert_eq!(bib.keys(BROKEN), ["ok1", "ok2"]);
    let err: Vec<&Item> = bib.errors().collect();
    assert_eq!(err.len(), 1);
    assert!(BROKEN[err[0].span.clone()].starts_with("@article{broken,"));
    assert!(err[0].error.is_some());
}

#[test]
fn at_sign_in_junk_is_flagged_like_bibtex_does() {
    // BibTeX starts a command at any `@` outside entries: `me@example.org (see)` is read as an
    // entry of type `example.org` with key `see` and errors. The parser keeps those bytes as an
    // Error item (UI: parse warning) and still finds the next entry.
    let src = "Mail me@example.org (see below)\n@misc{real, title={x}}\n";
    let bib = parse(src);
    tiles(src, &bib);
    assert_eq!(bib.keys(src), ["real"]);
    assert_eq!(bib.errors().count(), 1);
    // An `@` not followed by an identifier and a delimiter is just junk (no error).
    let src2 = "Mail me@example.org.\n\n@misc{real, title={x}}\n";
    let bib2 = parse(src2);
    assert_eq!((bib2.keys(src2), bib2.errors().count()), (vec!["real"], 0));
    if let Some((keys, blg)) = bibtex_keys(src) {
        assert!(blg.contains("error message"), "BibTeX also complains:\n{blg}");
        eprintln!("BibTeX keys for the junk-@ file: {keys:?}");
    }
}

#[test]
fn duplicate_keys_are_reported_case_insensitively() {
    let src = "@misc{Dup, title={a}}\n@misc{dup, title={b}}\n@misc{other}\n";
    assert_eq!(parse(src).duplicate_keys(src), ["dup"]);
}

/// Asserts that `out` equals `src` except inside `range`, which became `text`.
fn only_changed(src: &str, out: &str, e: &Edit) {
    assert_eq!(&out[..e.range.start], &src[..e.range.start], "prefix untouched");
    assert_eq!(&out[e.range.start + e.text.len()..], &src[e.range.end..], "suffix untouched");
}

fn no_lone_lf(s: &str) {
    let lone = s.match_indices('\n').filter(|(i, _)| *i == 0 || s.as_bytes()[i - 1] != b'\r').count();
    assert_eq!(lone, 0, "a CRLF file must not gain bare LF line endings");
}

#[test]
fn set_existing_field_touches_only_its_value() {
    for src in [TRICKY.to_string(), crlf(TRICKY)] {
        let bib = parse(&src);
        let e = set_field(&src, &bib, "texbook", "title", "The {\\TeX}book, 2nd ed.").unwrap();
        let out = apply(&src, std::slice::from_ref(&e)).unwrap();
        only_changed(&src, &out, &e);
        let bib2 = parse(&out);
        assert_eq!(bib2.keys(&out), all_keys());
        let t = bib2.entry(&out, "texbook").unwrap();
        assert_eq!(&out[t.fields[0].value.span.clone()], "{The {\\TeX}book, 2nd ed.}");
        assert_eq!(bib2.items.len(), bib.items.len());
    }
}

#[test]
fn add_field_copies_indentation_and_line_endings() {
    for src in [TRICKY.to_string(), crlf(TRICKY)] {
        let nl = eol(&src);
        let bib = parse(&src);
        let mut edits = vec![
            add_field(&src, &bib, "knuth1984", "doi", "10.1093/comjnl/27.2.97").unwrap(), // entry with trailing comma
            add_field(&src, &bib, "texbook", "edition", "Second").unwrap(),             // no trailing comma
            add_field(&src, &bib, "lonely", "note", "was empty\nnow two lines").unwrap(), // no fields at all
            add_field(&src, &bib, "doi:10.1000/xyz-2020", "license", "CC-BY").unwrap(),  // paren entry
        ];
        let out = apply(&src, &edits).unwrap();
        if nl == "\r\n" {
            no_lone_lf(&out);
        }
        let bib2 = parse(&out);
        assert_eq!(bib2.errors().count(), 0);
        assert_eq!(bib2.keys(&out), all_keys());
        let get = |k: &str, f: &str| {
            let e = bib2.entry(&out, k).unwrap();
            let v = &e.fields.iter().find(|x| &out[x.name.clone()] == f).unwrap().value;
            bib2.resolve(&out, v).unwrap()
        };
        assert_eq!(get("knuth1984", "doi"), "10.1093/comjnl/27.2.97");
        assert_eq!(get("texbook", "edition"), "Second");
        assert_eq!(get("lonely", "note"), format!("was empty{nl}now two lines"));
        assert_eq!(get("doi:10.1000/xyz-2020", "license"), "CC-BY");
        assert!(out.contains(&format!("pages     = {{97--111}},{nl}  month     = may,{nl}  publisher = pub,{nl}  doi = {{10.1093/comjnl/27.2.97}},{nl}}}")));
        // Each edit is an insertion: deleting the inserted text gives back the original.
        edits.sort_by_key(|e| e.range.start);
        let mut back = out.clone();
        for e in edits.iter().rev() {
            let start = e.range.start + edits.iter().filter(|x| x.range.start < e.range.start).map(|x| x.text.len()).sum::<usize>();
            back.replace_range(start..start + e.text.len(), "");
        }
        assert_eq!(back, src);
    }
}

#[test]
fn remove_first_middle_last_and_only_field() {
    let src = "@misc{a,\n  one = {1},\n  two = {2},\n  three = {3}\n}\n@misc{b,\n  only = {x},\n}\n";
    let bib = parse(src);
    let run = |key: &str, f: &str| apply(src, &[remove_field(src, &bib, key, f).unwrap()]).unwrap();
    assert_eq!(run("a", "one"), src.replace("one = {1},\n  ", ""));
    assert_eq!(run("a", "two"), src.replace(",\n  two = {2}", ""));
    assert_eq!(run("a", "three"), src.replace(",\n  three = {3}", ""));
    assert_eq!(run("b", "only"), src.replace("b,\n  only = {x},", "b,"));
    for f in ["one", "two", "three"] {
        let out = run("a", f);
        let b2 = parse(&out);
        assert_eq!(b2.errors().count(), 0);
        assert_eq!(b2.entry(&out, "a").unwrap().fields.len(), 2);
    }
    assert_eq!(remove_field(src, &bib, "a", "nope"), Err(EditError::NoSuchField("nope".into())));
}

#[test]
fn append_entry_checks_collisions_and_keeps_the_original_as_prefix() {
    for src in [TRICKY.to_string(), crlf(TRICKY)] {
        let bib = parse(&src);
        assert_eq!(
            append_entry(&src, &bib, "article", "KNUTH1984", &[]),
            Err(EditError::KeyCollision("KNUTH1984".into()))
        );
        let e = append_entry(&src, &bib, "article", "new2026", &[("author", "Ada {Lovelace}"), ("title", "Notes & 100% {Q}"), ("year", "2026")]).unwrap();
        let out = apply(&src, &[e]).unwrap();
        assert!(out.starts_with(&src), "append never rewrites existing bytes");
        if eol(&src) == "\r\n" {
            no_lone_lf(&out);
        }
        let bib2 = parse(&out);
        let mut keys = all_keys();
        keys.push("new2026");
        assert_eq!(bib2.keys(&out), keys);
        assert_eq!(append_entry(&src, &bib, "article", "x", &[("title", "unbalanced {")]), Err(EditError::UnbalancedBraces));
        assert!(matches!(append_entry(&src, &bib, "article", "has space", &[]), Err(EditError::InvalidKey(_))));
    }
    // Separator rules on small files.
    for (src, expect_prefix) in [("", ""), ("@misc{a}", "@misc{a}\n\n"), ("@misc{a}\n", "@misc{a}\n\n"), ("@misc{a}\n\n", "@misc{a}\n\n")] {
        let out = apply(src, &[append_entry(src, &parse(src), "misc", "b", &[]).unwrap()]).unwrap();
        assert_eq!(out, format!("{expect_prefix}@misc{{b,\n}}\n"));
    }
}

#[test]
fn rename_key_and_overlapping_edits() {
    let src = TRICKY;
    let bib = parse(src);
    let e = rename_key(src, &bib, "lonely", "lonely2").unwrap();
    let out = apply(src, std::slice::from_ref(&e)).unwrap();
    only_changed(src, &out, &e);
    assert!(parse(&out).entry(&out, "lonely2").is_some());
    assert!(matches!(rename_key(src, &bib, "lonely", "Texbook"), Err(EditError::KeyCollision(_))));
    let a = set_field(src, &bib, "texbook", "title", "x").unwrap();
    assert_eq!(apply(src, &[a.clone(), a]), Err(EditError::Overlap));
}

// ---------------------------------------------------------------------------------------------
// Ground truth: real BibTeX must see exactly the entries the parser sees.
// ---------------------------------------------------------------------------------------------

fn texbin() -> Option<&'static Path> {
    ["/Library/TeX/texbin", "/usr/local/texlive/2026/bin/universal-darwin", "/usr/bin"]
        .into_iter()
        .map(Path::new)
        .find(|d| d.join("bibtex").exists() && d.join("pdflatex").exists())
}

/// Runs pdflatex + bibtex with `\nocite{*}` and returns the keys of the generated `\bibitem`s.
fn bibtex_keys(bib_src: &str) -> Option<(Vec<String>, String)> {
    let bin = texbin()?;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("refs.bib"), bib_src).unwrap();
    std::fs::write(
        dir.path().join("main.tex"),
        "\\documentclass{article}\n\\begin{document}\n\\nocite{*}\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n",
    )
    .unwrap();
    let run = |prog: &str, args: &[&str]| {
        Command::new(bin.join(prog))
            .args(args)
            .current_dir(dir.path())
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", dir.path())
            .env("openout_any", "p")
            .output()
            .unwrap()
    };
    let o = run("pdflatex", &["-no-shell-escape", "-interaction=nonstopmode", "main.tex"]);
    assert!(o.status.success(), "pdflatex failed: {}", String::from_utf8_lossy(&o.stdout));
    let b = run("bibtex", &["main"]);
    let blg = std::fs::read_to_string(dir.path().join("main.blg")).unwrap_or_default();
    let bbl = std::fs::read(dir.path().join("main.bbl")).unwrap_or_default();
    let bbl = String::from_utf8_lossy(&bbl);
    let mut keys: Vec<String> = bbl
        .match_indices("\\bibitem{")
        .map(|(i, m)| {
            let rest = &bbl[i + m.len()..];
            rest[..rest.find('}').unwrap()].to_string()
        })
        .collect();
    keys.sort();
    let _ = b;
    Some((keys, blg))
}

#[test]
fn bibtex_sees_the_same_entries_before_and_after_edits() {
    let Some((mut truth, blg)) = bibtex_keys(TRICKY) else {
        eprintln!("SKIP: bibtex not installed");
        return;
    };
    let mut ours: Vec<String> = parse(TRICKY).keys(TRICKY).iter().map(|s| s.to_string()).collect();
    ours.sort();
    truth.dedup();
    assert_eq!(ours, truth, "parser keys == BibTeX \\bibitem keys\n{blg}");
    assert!(!blg.contains("error message"), "BibTeX reported errors:\n{blg}");

    // Same after a batch of span edits (set, add, remove, rename, append) on the CRLF variant.
    let src = crlf(TRICKY);
    let bib = parse(&src);
    let edits = vec![
        set_field(&src, &bib, "knuth1984", "title", "Literate Programming (revised)").unwrap(),
        add_field(&src, &bib, "texbook", "edition", "Second").unwrap(),
        remove_field(&src, &bib, "müller2020", "unknownfield").unwrap(),
        rename_key(&src, &bib, "lonely", "lonely-renamed").unwrap(),
        append_entry(&src, &bib, "inproceedings", "new2026", &[("author", "A. Author"), ("title", "New & {Shiny}"), ("booktitle", "Conf"), ("year", "2026")]).unwrap(),
    ];
    let out = apply(&src, &edits).unwrap();
    let (truth2, blg2) = bibtex_keys(&out).unwrap();
    let mut ours2: Vec<String> = parse(&out).keys(&out).iter().map(|s| s.to_string()).collect();
    ours2.sort();
    assert_eq!(ours2, truth2, "{blg2}");
    assert!(truth2.contains(&"new2026".to_string()) && truth2.contains(&"lonely-renamed".to_string()));
    assert!(!blg2.contains("error message"), "{blg2}");
}

// ---------------------------------------------------------------------------------------------
// The maintained alternative (biblatex 0.12, used by Typst), for the FINDINGS comparison.
// ---------------------------------------------------------------------------------------------

#[test]
fn comparison_biblatex_crate() {
    // 1) One malformed entry makes the whole parse fail: no partial results.
    assert!(biblatex::Bibliography::parse(BROKEN).is_err());
    assert!(biblatex::RawBibliography::parse(BROKEN).is_err());

    // 2) On the tricky (valid) file: which entries survive?
    let raw = biblatex::RawBibliography::parse(TRICKY);
    let raw_keys: Option<Vec<String>> = raw.as_ref().ok().map(|r| r.entries.iter().map(|e| e.v.key.v.to_string()).collect());
    eprintln!("biblatex RawBibliography on TRICKY: {:?}", raw.as_ref().map(|r| r.entries.len()).map_err(|e| format!("{e:?}")));
    eprintln!("biblatex raw keys: {raw_keys:?}");
    let full = biblatex::Bibliography::parse(TRICKY);
    match &full {
        Ok(b) => {
            let out = b.to_bibtex_string();
            eprintln!("biblatex Bibliography: {} entries; reserialized {} bytes vs {} source bytes", b.len(), out.len(), TRICKY.len());
            // Reserialization drops @comment, junk, @preamble formatting and reorders/normalizes fields.
            assert_ne!(out, TRICKY);
            assert!(!out.contains("jabref-meta"));
        }
        Err(e) => eprintln!("biblatex Bibliography::parse(TRICKY) failed: {e:?}"),
    }
    // 3) It treats `%` as a comment outside entries; BibTeX does not (see the ground-truth test).
    if let Some(k) = raw_keys {
        assert!(!k.contains(&"commented".to_string()), "biblatex skips the %-prefixed entry that BibTeX reads");
    }
    // 4) Duplicate keys (case-sensitive here) fail the whole Bibliography.
    assert!(biblatex::Bibliography::parse("@misc{a, title={x}}\n@misc{a, title={y}}\n").is_err());
}
