//! Open-document mirror so a restarted server can be replayed with the
//! current buffer text (not the file on disk).

use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Doc {
    pub language_id: String,
    pub version: i64,
    pub text: String,
}

#[derive(Default, Debug)]
pub struct Docs {
    pub open: BTreeMap<String, Doc>,
}

impl Docs {
    pub fn did_open(&mut self, p: &Value) -> Option<()> {
        let td = p.get("textDocument")?;
        self.open.insert(
            td.get("uri")?.as_str()?.to_owned(),
            Doc {
                language_id: td.get("languageId")?.as_str()?.to_owned(),
                version: td.get("version")?.as_i64()?,
                text: td.get("text")?.as_str()?.to_owned(),
            },
        );
        Some(())
    }

    pub fn did_change(&mut self, p: &Value) -> Option<()> {
        let td = p.get("textDocument")?;
        let doc = self.open.get_mut(td.get("uri")?.as_str()?)?;
        for change in p.get("contentChanges")?.as_array()? {
            let text = change.get("text")?.as_str()?;
            match change.get("range") {
                None => doc.text = text.to_owned(),
                Some(r) => {
                    let start = offset(&doc.text, pos(r.get("start")?)?)?;
                    let end = offset(&doc.text, pos(r.get("end")?)?)?;
                    doc.text.replace_range(start..end.max(start), text);
                }
            }
        }
        doc.version = td.get("version")?.as_i64()?;
        Some(())
    }

    pub fn did_close(&mut self, p: &Value) -> Option<()> {
        self.open
            .remove(p.get("textDocument")?.get("uri")?.as_str()?);
        Some(())
    }

    /// didOpen messages for a fresh server; text carries the extra trailing
    /// newline the bridge always gives the server copy (see `client_message`).
    pub fn replay_messages(&self) -> Vec<Value> {
        self.open
            .iter()
            .map(|(uri, d)| {
                json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{
                    "uri": uri, "languageId": d.language_id, "version": d.version, "text": format!("{}\n", d.text) }}})
            })
            .collect()
    }
}

fn pos(v: &Value) -> Option<(usize, usize)> {
    Some((
        v.get("line")?.as_u64()? as usize,
        v.get("character")?.as_u64()? as usize,
    ))
}

/// Byte offset of an LSP position (0-based line, UTF-16 character).
/// Line breaks: `\n`, `\r\n`, `\r`. Characters past the line end clamp to it.
pub fn offset(text: &str, (line, character): (usize, usize)) -> Option<usize> {
    let mut cur_line = 0;
    let mut idx = 0;
    let bytes = text.as_bytes();
    while cur_line < line {
        let rel = text[idx..].find(['\n', '\r'])?;
        idx += rel;
        if bytes[idx] == b'\r' && bytes.get(idx + 1) == Some(&b'\n') {
            idx += 2;
        } else {
            idx += 1;
        }
        cur_line += 1;
    }
    let mut units = 0;
    for (i, ch) in text[idx..].char_indices() {
        if units >= character || ch == '\n' || ch == '\r' {
            return Some(idx + i);
        }
        units += ch.len_utf16();
    }
    Some(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offsets_and_incremental_edits() {
        let text = "a👩‍🔬b\r\nñx\nlast";
        assert_eq!(offset(text, (0, 1)), Some(1));
        assert_eq!(offset(text, (0, 6)), Some("a👩‍🔬".len()));
        assert_eq!(offset(text, (1, 1)), Some(text.find('x').unwrap()));
        assert_eq!(offset(text, (2, 99)), Some(text.len()));

        let mut d = Docs::default();
        d.did_open(&json!({"textDocument":{"uri":"file:///p/a.tex","languageId":"latex","version":1,"text":text}}));
        d.did_change(&json!({"textDocument":{"uri":"file:///p/a.tex","version":2},
            "contentChanges":[{"range":{"start":{"line":1,"character":1},"end":{"line":1,"character":2}},"text":"YZ"}]}));
        assert_eq!(d.open["file:///p/a.tex"].text, "a👩‍🔬b\r\nñYZ\nlast");
        assert_eq!(d.open["file:///p/a.tex"].version, 2);
    }
}
