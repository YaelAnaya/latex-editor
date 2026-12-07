use super::*;

/// Recorded CLI output (tests/fixtures/synctex-geometry/recorded, see its README).
fn recorded(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/synctex-geometry/recorded")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The snapshot root TeX recorded for `main.tex` while the fixtures were
/// made (`index.json`).
fn main_root() -> String {
    recorded("index.json")
        .split("\"snapshotRoot\": \"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("index.json names the snapshot root")
        .to_owned()
}

fn geometry_paths() -> ProjectPaths {
    let root = main_root();
    ProjectPaths::new(
        vec![root.clone(), root.trim_start_matches("/private").into()],
        [
            "main.tex",
            "cropped.tex",
            "rotated.tex",
            "alternatives.tex",
            "capítulos/sección.tex",
        ]
        .map(String::from),
    )
}

#[test]
fn parses_a_recorded_view_record() {
    let p = parse_view(&recorded("main-view-MARKALPHA.txt"));
    assert_eq!(p.malformed, 0);
    assert_eq!(
        p.records,
        [ViewRecord {
            page: 1,
            x: 141.279266,
            y: 102.647308,
            h: 70.866135,
            v: 104.584015,
            width: 453.543304,
            height: 8.798183,
        }]
    );
    // The line box: left edge h, top v - H.
    let b = line_box(&p.records[0]);
    assert_eq!(
        (b.page, b.x, b.width, b.height),
        (1, 70.866135, 453.543304, 8.798183)
    );
    assert!((b.y - (104.584015 - 8.798183)).abs() < 1e-9);
}

#[test]
fn parses_several_records_in_the_cli_order() {
    let p = parse_view(&recorded("alternatives-view-MARKZETA.txt"));
    assert_eq!(p.malformed, 0);
    let pages: Vec<u32> = p.records.iter().map(|r| r.page).collect();
    assert_eq!(pages, [1, 1, 2, 2]);
    let boxes = forward_boxes(&p.records);
    assert_eq!(boxes.len(), 4);
    // The CLI's ranking is kept: not re-sorted by position.
    assert_eq!(boxes[0].y.to_bits(), (772.817993f64 - 8.855677).to_bits());
    assert!(boxes[0].y > boxes[1].y);
}

#[test]
fn an_empty_result_has_no_records() {
    for out in [
        recorded("empty-edit.txt"),
        String::new(),
        "SyncTeX Warning: No tag for /x/nope.tex\n".into(),
        "SyncTeX result begin\nSyncTeX result end\n".into(),
    ] {
        assert_eq!(parse_view(&out).records, []);
        assert_eq!(parse_edit(&out).records, []);
        assert_eq!(parse_edit(&out).malformed, 0);
    }
}

#[test]
fn malformed_records_are_dropped_and_unknown_keys_ignored() {
    let p = parse_view(&recorded("malformed-view.txt"));
    // Missing `H`, `W:wide`, `Page:0`, and the record cut at the end.
    assert_eq!(p.malformed, 4);
    assert_eq!(p.records.len(), 1, "the record with an unknown key is kept");
    assert_eq!(p.records[0].page, 2);
    assert_eq!(p.records[0].v, 94.721115);
    // Non-finite numbers are not numbers.
    let p = parse_view(
        "SyncTeX result begin\nOutput:o\nPage:1\nx:inf\ny:1\nh:1\nv:1\nW:1\nH:1\nSyncTeX result end\n",
    );
    assert_eq!((p.records.len(), p.malformed), (0, 1));
    let p = parse_view("SyncTeX result begin\nOutput:o\nPage:1\nx:NaN\ny:1\nh:1\nv:1\nW:1\nH:1\n");
    assert_eq!((p.records.len(), p.malformed), (0, 1));
}

#[test]
fn records_start_at_output_or_at_a_repeated_key() {
    // Two records without `Output:` between them.
    let out = "SyncTeX result begin\nPage:1\nx:1\ny:2\nh:3\nv:4\nW:5\nH:6\nPage:2\nx:1\ny:2\nh:3\nv:4\nW:5\nH:6\nSyncTeX result end\n";
    let p = parse_view(out);
    assert_eq!(p.records.iter().map(|r| r.page).collect::<Vec<_>>(), [1, 2]);
    // Lines outside the result block never count.
    let p = parse_view("Page:1\nx:1\ny:2\nh:3\nv:4\nW:5\nH:6\n");
    assert_eq!(p.records, []);
}

#[test]
fn parses_recorded_edit_records_with_column_minus_one() {
    let root = main_root();
    let p = parse_edit(&recorded("main-edit-MARKGAMMA.txt"));
    assert_eq!(p.malformed, 0);
    assert_eq!(
        p.records,
        [EditRecord {
            input: format!("{root}/./capítulos/sección.tex"),
            line: 4,
            column: None,
        }]
    );
    let p = parse_edit(
        "SyncTeX result begin\nOutput:o\nInput:/a/b.tex\nLine:3\nColumn:7\nSyncTeX result end\nSyncTeX result begin\nOutput:o\nInput:\nLine:3\nOutput:o\nInput:/a/c.tex\nLine:-2\nSyncTeX result end\n",
    );
    assert_eq!(p.records.len(), 1);
    assert_eq!(p.records[0].column, Some(7));
    assert_eq!(p.malformed, 2, "empty Input, negative Line");
}

#[test]
fn duplicates_are_removed_and_results_capped() {
    let r = ViewRecord {
        page: 1,
        x: 1.0,
        y: 2.0,
        h: 10.0,
        v: 20.0,
        width: 30.0,
        height: 5.0,
    };
    // pdfTeX repeats the same box (line 1 of the fixture's main.tex).
    assert_eq!(forward_boxes(&[r, r, r]).len(), 1);
    let many: Vec<ViewRecord> = (0..40)
        .map(|i| ViewRecord {
            v: 20.0 + f64::from(i),
            ..r
        })
        .collect();
    let boxes = forward_boxes(&many);
    assert_eq!(boxes.len(), MAX_RESULTS);
    assert_eq!(boxes[0].y, 15.0, "the first records are kept, in order");
    // The same over the CLI's text format.
    let mut out = String::from("SyncTeX result begin\n");
    for i in 0..40 {
        out.push_str(&format!(
            "Output:o\nPage:{}\nx:1\ny:2\nh:3\nv:{}\nW:5\nH:6\n",
            1 + i % 3,
            100 + i
        ));
    }
    out.push_str("SyncTeX result end\n");
    let p = parse_view(&out);
    assert_eq!(p.records.len(), 40);
    assert_eq!(forward_boxes(&p.records).len(), MAX_RESULTS);

    let paths = ProjectPaths::new(vec!["/s".into()], ["a.tex".to_owned()]);
    let edits: Vec<EditRecord> = (1..=40)
        .flat_map(|line| {
            [
                EditRecord {
                    input: "/s/./a.tex".into(),
                    line,
                    column: None,
                },
                EditRecord {
                    input: "/s/a.tex".into(),
                    line,
                    column: None,
                },
            ]
        })
        .collect();
    let found = inverse_locations(&edits, &paths);
    assert_eq!(found.len(), MAX_RESULTS);
    assert_eq!(found[1].line, 2, "the same path and line once");
}

#[test]
fn negative_widths_and_heights_make_proper_boxes() {
    let b = line_box(&ViewRecord {
        page: 1,
        x: 0.0,
        y: 0.0,
        h: 100.0,
        v: 50.0,
        width: -40.0,
        height: -3.0,
    });
    assert_eq!((b.x, b.y, b.width, b.height), (60.0, 50.0, 40.0, 0.0));
}

#[test]
fn cut_output_keeps_whole_lines_only() {
    let out = "SyncTeX result begin\nOutput:o\nPage:1\nx:1\ny:2\nh:3\nv:4\nW:5\nH:6.5";
    assert_eq!(whole_lines(out, false), out);
    let cut = whole_lines(out, true);
    assert!(cut.ends_with("W:5\n"));
    // `H:6.5` cut to `H:6` must not become a box of the wrong height.
    assert_eq!(parse_view(cut).records, []);
    assert_eq!(whole_lines("no newline at all", true), "");
}

#[test]
fn snapshot_names_map_to_project_paths() {
    let root = main_root();
    let p = geometry_paths();
    // TeX records `<cwd>/./<name>`; with and without `/private`.
    assert_eq!(
        p.project_path(&format!("{root}/./capítulos/sección.tex"))
            .as_deref(),
        Some("capítulos/sección.tex")
    );
    assert_eq!(
        p.project_path(&format!("{}/main.tex", root.trim_start_matches("/private")))
            .as_deref(),
        Some("main.tex")
    );
    // `..` resolved lexically, staying inside the snapshot.
    assert_eq!(
        p.project_path(&format!("{root}/capítulos/../main.tex"))
            .as_deref(),
        Some("main.tex")
    );
    // Every recorded inverse result maps to its marker's file, through the
    // snapshot root of its own Main Document (`index.json`).
    let index = recorded("index.json");
    let roots: Vec<String> = index
        .split("\"snapshotRoot\": \"")
        .skip(1)
        .filter_map(|s| s.split('"').next().map(str::to_owned))
        .collect();
    assert_eq!(roots.len(), 4);
    let p = ProjectPaths::new(
        roots,
        [
            "main.tex",
            "cropped.tex",
            "rotated.tex",
            "alternatives.tex",
            "capítulos/sección.tex",
        ]
        .map(String::from),
    );
    for (file, want) in [
        ("main-edit-MARKALPHA.txt", ("main.tex", 8)),
        ("main-edit-MARKGAMMA.txt", ("capítulos/sección.tex", 4)),
        ("cropped-edit-MARKCROPB.txt", ("cropped.tex", 10)),
        ("rotated-edit-MARKROTA.txt", ("rotated.tex", 6)),
        ("alternatives-edit-MARKZETA.txt", ("alternatives.tex", 8)),
    ] {
        let found = inverse_locations(&parse_edit(&recorded(file)).records, &p);
        assert_eq!(
            found.first().map(|l| (l.path.as_str(), l.line)),
            Some(want),
            "{file}"
        );
    }
}

#[test]
fn names_outside_the_manifest_or_the_snapshot_are_dropped() {
    let root = main_root();
    let p = geometry_paths();
    for input in [
        // `..` escaping the snapshot (into a sibling Main Document's snapshot).
        format!("{root}/../../other-0123/src/main.tex"),
        format!("{root}/../src2/main.tex"),
        // Above `/`.
        "/../../etc/passwd".into(),
        // A TeX distribution file.
        "/usr/local/texlive/2026/texmf-dist/tex/latex/base/article.cls".into(),
        // The aux file and anything else a Build wrote.
        format!("{root}/_latex-editor-out/main.aux"),
        // A file of the snapshot that is not in the manifest (e.g. a link,
        // which the snapshot never copies, or a file a later Build added).
        format!("{root}/capítulos/enlace.tex"),
        // Relative names and the root itself.
        "capítulos/sección.tex".into(),
        root.clone(),
        format!("{root}/"),
        // A prefix that only looks like the root.
        format!("{root}x/main.tex"),
        // Not a valid Project path.
        format!("{root}/.git/config"),
        String::new(),
    ] {
        assert_eq!(p.project_path(&input), None, "{input}");
    }
}

#[test]
fn nfc_and_nfd_spellings_map_only_through_a_unique_match() {
    let nfd = "capi\u{301}tulos/seccio\u{301}n.tex";
    let nfc = "cap\u{ed}tulos/secci\u{f3}n.tex";
    assert_ne!(nfd, nfc);
    assert_eq!(decompose(nfc), nfd);
    assert_eq!(decompose(nfd), nfd);
    // Manifest holds the NFD name (as listed); TeX recorded the NFC one.
    let p = ProjectPaths::new(vec!["/s".into()], [nfd.to_owned(), "main.tex".into()]);
    assert_eq!(p.project_path(&format!("/s/./{nfc}")).as_deref(), Some(nfd));
    assert_eq!(p.project_path(&format!("/s/{nfd}")).as_deref(), Some(nfd));
    // And the reverse.
    let p = ProjectPaths::new(vec!["/s".into()], [nfc.to_owned()]);
    assert_eq!(p.project_path(&format!("/s/{nfd}")).as_deref(), Some(nfc));
    // Two entries that decompose alike (both spellings exist): exact only, never a guess.
    let both = ProjectPaths::new(vec!["/s".into()], [nfd.to_owned(), nfc.to_owned()]);
    assert_eq!(
        both.project_path(&format!("/s/{nfc}")).as_deref(),
        Some(nfc)
    );
    assert_eq!(
        both.project_path(&format!("/s/{nfd}")).as_deref(),
        Some(nfd)
    );
    let three = ProjectPaths::new(
        vec!["/s".into()],
        ["a\u{301}.tex".to_owned(), "\u{e1}.tex".to_owned()],
    );
    assert_eq!(three.entry("\u{e1}.tex").as_deref(), Some("\u{e1}.tex"));
    assert_eq!(
        ProjectPaths::new(
            vec!["/s".into()],
            ["a\u{301}.tex".to_owned(), "\u{e1}.tex".to_owned()]
        )
        .project_path("/s/a\u{301}\u{301}.tex"),
        None
    );
    // Letters that differ are never equal after decomposition.
    assert_ne!(decompose("seccio\u{301}n"), decompose("seccio\u{300}n"));
    assert_ne!(decompose("\u{f1}"), decompose("n"));
    // Kana with dakuten (common in NFD names on macOS) and Cyrillic.
    assert_eq!(decompose("\u{304c}"), "\u{304b}\u{3099}");
    assert_eq!(decompose("\u{439}"), "\u{438}\u{306}");
}

#[test]
fn the_decomposition_table_is_sorted_and_canonical() {
    assert!(nfd::DECOMPOSED.windows(2).all(|w| w[0].0 < w[1].0));
    for (c, d) in nfd::DECOMPOSED {
        let mut chars = d.chars();
        let base = chars.next().unwrap();
        assert!(
            nfd::DECOMPOSED
                .binary_search_by(|(k, _)| k.cmp(&base))
                .is_err(),
            "{c:?}: fully decomposed"
        );
        assert!(chars.all(|m| !m.is_alphanumeric() || ('\u{3099}'..='\u{309a}').contains(&m)));
    }
}

#[test]
fn freshness_decision_table() {
    let h = "ab".repeat(32);
    let other = "cd".repeat(32);
    assert_eq!(freshness(Some(&h), Some(&h)), Freshness::Fresh);
    assert_eq!(freshness(Some(&h), Some(&other)), Freshness::DiskChanged);
    assert_eq!(freshness(Some(&h), None), Freshness::Deleted);
    assert_eq!(freshness(None, Some(&h)), Freshness::NotInBuild);
    assert_eq!(freshness(None, None), Freshness::NotInBuild);
    assert_eq!(
        [
            Freshness::DiskChanged,
            Freshness::Deleted,
            Freshness::NotInBuild
        ]
        .map(Freshness::as_str),
        ["diskChanged", "deleted", "notInBuild"]
    );
}

#[test]
fn page_boxes_follow_pdfjs_rules() {
    let a4 = [0.0, 0.0, 595.276, 841.89];
    // No CropBox: the MediaBox.
    let b = page_boxes(Some(a4), None, None);
    assert_eq!((b.media, b.crop, b.rotate), (a4, a4, 0));
    // A CropBox inside, given in any corner order.
    let b = page_boxes(Some(a4), Some([530.0, 800.0, 40.0, 60.0]), Some(90));
    assert_eq!((b.crop, b.rotate), ([40.0, 60.0, 530.0, 800.0], 90));
    // Clipped to the MediaBox; one outside it is ignored.
    assert_eq!(
        page_boxes(Some(a4), Some([-10.0, -10.0, 300.0, 900.0]), None).crop,
        [0.0, 0.0, 300.0, 841.89]
    );
    assert_eq!(
        page_boxes(Some(a4), Some([700.0, 0.0, 800.0, 10.0]), None).crop,
        a4
    );
    // No or a degenerate MediaBox: Letter.
    assert_eq!(page_boxes(None, None, None).media, DEFAULT_MEDIA);
    assert_eq!(
        page_boxes(Some([0.0, 0.0, 0.0, 10.0]), None, None).media,
        DEFAULT_MEDIA
    );
    assert_eq!(
        page_boxes(Some([0.0, f64::NAN, 1.0, 1.0]), None, None).media,
        DEFAULT_MEDIA
    );
    // `/Rotate` normalized; not a multiple of 90: 0.
    for (r, want) in [
        (0, 0),
        (90, 90),
        (-90, 270),
        (450, 90),
        (720, 0),
        (45, 0),
        (-180, 180),
    ] {
        assert_eq!(page_boxes(None, None, Some(r)).rotate, want, "{r}");
    }
}

#[test]
fn a_case_insensitive_volume_maps_through_a_unique_folded_match() {
    let p = ProjectPaths::new(
        vec!["/s".into()],
        [
            "chapter.tex".to_owned(),
            "capi\u{301}tulos/Seccio\u{301}n.tex".into(),
        ],
    );
    // `\input{Chapter}` opened `chapter.tex` on a case-insensitive volume.
    assert_eq!(
        p.project_path("/s/./Chapter.tex").as_deref(),
        Some("chapter.tex")
    );
    // Case and normalization together (NFC + another case → the NFD entry).
    assert_eq!(
        p.project_path("/s/CAP\u{cd}TULOS/secci\u{f3}n.tex")
            .as_deref(),
        Some("capi\u{301}tulos/Seccio\u{301}n.tex")
    );
    // Two entries that differ only in case: exact names map, another case to nothing.
    let both = ProjectPaths::new(vec!["/s".into()], ["a.tex".to_owned(), "A.tex".into()]);
    assert_eq!(both.project_path("/s/a.tex").as_deref(), Some("a.tex"));
    assert_eq!(both.project_path("/s/A.tex").as_deref(), Some("A.tex"));
    assert_eq!(both.project_path("/s/a.TEX"), None);
    // The Greek singletons are canonically their targets.
    assert_eq!(decompose("a\u{37e}b"), "a;b");
    assert_eq!(decompose("\u{387}"), "\u{b7}");
}

fn fixture_source(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/synctex-geometry")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn lines_past_the_end_of_the_file_are_refused_and_lines_inside_kept() {
    assert_eq!(line_count(b""), 1);
    assert_eq!(line_count(b"a"), 1);
    assert_eq!(
        line_count(b"a\n"),
        2,
        "the empty line after a final line feed"
    );
    assert_eq!(line_count(b"a\r\nb\r\n%c\n\n"), 5);
    let lines = line_count(fixture_source("main.tex").as_bytes());
    assert_eq!(lines, 21);
    for inside in [1, 2, 9, 20, 21] {
        assert!(!past_end(inside, lines), "{inside}");
    }
    for past in [22, 200, u32::MAX] {
        assert!(past_end(past, lines), "{past}");
    }
    // The recorded CLI answers every one of them with its nearest record:
    // kept inside the file, refused past its end (the backend never runs it).
    for file in [
        "main-view-line2.txt",
        "main-view-line7.txt",
        "main-view-line21.txt",
        "cropped-view-line3.txt",
        "main-view-line22.txt",
        "main-view-line200.txt",
    ] {
        assert!(
            !forward_boxes(&parse_view(&recorded(file)).records).is_empty(),
            "{file}"
        );
    }
}

#[test]
fn huge_or_non_finite_boxes_fall_back_like_pdfjs() {
    let a4 = [0.0, 0.0, 595.276, 841.89];
    assert_eq!(
        page_boxes(Some([0.0, 0.0, 1e30, 1e30]), None, None).media,
        DEFAULT_MEDIA
    );
    assert_eq!(
        page_boxes(Some([0.0, 0.0, f64::INFINITY, 1.0]), None, None).media,
        DEFAULT_MEDIA
    );
    assert_eq!(
        page_boxes(Some(a4), Some([f64::NAN, 0.0, 1.0, 1.0]), None).crop,
        a4
    );
    assert_eq!(
        page_boxes(Some(a4), Some([0.0, 0.0, 2e6, 10.0]), None).crop,
        a4
    );
    assert_eq!(page_boxes(None, None, Some(i64::MAX)).rotate, 0);
    assert_eq!(page_boxes(None, None, Some(i64::MIN)).rotate, 0);
}

#[test]
fn the_round_trip_check_holds_every_recorded_marker_point() {
    // Every recorded `synctex view` box holds its own centre and its left and
    // right ends (where a word sits), on its page only: the M5-04 round trip
    // drops none of the recorded answers.
    for name in [
        "main-view-MARKALPHA.txt",
        "main-view-MARKBETA.txt",
        "main-view-MARKDELTA.txt",
        "main-view-MARKEPSILON.txt",
        "main-view-MARKGAMMA.txt",
        "cropped-view-MARKCROPA.txt",
        "cropped-view-MARKCROPB.txt",
        "rotated-view-MARKROTA.txt",
        "rotated-view-MARKROTB.txt",
        "alternatives-view-MARKZETA.txt",
    ] {
        let boxes = forward_boxes(&parse_view(&recorded(name)).records);
        assert!(!boxes.is_empty(), "{name}");
        for b in &boxes {
            let mid = b.y + b.height / 2.0;
            for x in [b.x + 1.0, b.x + b.width / 2.0, b.x + b.width - 1.0] {
                assert!(holds_point(&boxes, b.page, x, mid), "{name} at {x}");
            }
            // On a descender just below the baseline.
            assert!(
                holds_point(&boxes, b.page, b.x + 5.0, b.y + b.height + 2.0),
                "{name}"
            );
            // Not on another page, not a line above or below.
            assert!(!holds_point(&[*b], b.page + 1, b.x + 5.0, mid), "{name}");
            assert!(!holds_point(&[*b], b.page, b.x + 5.0, b.y - 12.0), "{name}");
            assert!(
                !holds_point(&[*b], b.page, b.x + 5.0, b.y + b.height + 12.0),
                "{name}"
            );
        }
    }
}
