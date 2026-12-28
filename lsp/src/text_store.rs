use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use lsp_types::{TextDocumentPositionParams, Url};
use tree_sitter::{InputEdit, Parser, Point, Tree};

struct DocumentState {
    text: String,
    tree: Option<Tree>,
}

pub struct TextStore {
    documents: HashMap<String, DocumentState>,
    parser: Parser,
}

impl TextStore {
    fn new() -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(tree_sitter_html::language())
            .expect("could not load html grammer");
        Self {
            documents: HashMap::new(),
            parser,
        }
    }

    pub fn insert(&mut self, uri: String, text: String) {
        if let Some(doc) = self.documents.get_mut(&uri) {
            if doc.text == text {
                return;
            }

            let new_tree = if let Some(mut old_tree) = doc.tree.take() {
                let edit = compute_input_edit(doc.text.as_bytes(), text.as_bytes());
                old_tree.edit(&edit);
                self.parser.parse(&text, Some(&old_tree))
            } else {
                self.parser.parse(&text, None)
            };

            doc.text = text;
            doc.tree = new_tree;
        } else {
            let tree = self.parser.parse(&text, None);
            self.documents.insert(uri, DocumentState { text, tree });
        }
    }

    pub fn get_text(&self, uri: &str) -> Option<&str> {
        self.documents.get(uri).map(|doc| doc.text.as_str())
    }

    pub fn with_document_and_tree<R>(
        &mut self,
        uri: &str,
        f: impl FnOnce(&str, &Tree) -> R,
    ) -> Option<R> {
        let doc = self.documents.get_mut(uri)?;
        if doc.tree.is_none() {
            doc.tree = self.parser.parse(&doc.text, None);
        }
        let tree = doc.tree.as_ref()?;
        Some(f(&doc.text, tree))
    }
}

/// Compute the minimal non-overlapping single-diff byte span `(start, old_end, new_end)`
/// transforming `old` into `new`.
pub(crate) fn compute_edit_span(old: &[u8], new: &[u8]) -> (usize, usize, usize) {
    let min_len = old.len().min(new.len());
    let mut start = 0;
    while start + 64 <= min_len && old[start..start + 64] == new[start..start + 64] {
        start += 64;
    }
    while start < min_len && old[start] == new[start] {
        start += 1;
    }

    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end - start >= 64
        && new_end - start >= 64
        && old[old_end - 64..old_end] == new[new_end - 64..new_end]
    {
        old_end -= 64;
        new_end -= 64;
    }
    while old_end > start && new_end > start && old[old_end - 1] == new[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }

    (start, old_end, new_end)
}

fn point_at_byte(bytes: &[u8], offset: usize) -> Point {
    let prefix = &bytes[..offset];
    let row = prefix.iter().filter(|&&b| b == b'\n').count();
    let column = match prefix.iter().rposition(|&b| b == b'\n') {
        Some(idx) => offset - (idx + 1),
        None => offset,
    };
    Point::new(row, column)
}

fn advance_point(base: Point, slice: &[u8]) -> Point {
    let newlines = slice.iter().filter(|&&b| b == b'\n').count();
    if newlines == 0 {
        Point::new(base.row, base.column + slice.len())
    } else {
        let last_nl = slice
            .iter()
            .rposition(|&b| b == b'\n')
            .expect("newlines > 0 guarantees a newline exists");
        Point::new(base.row + newlines, slice.len() - (last_nl + 1))
    }
}

fn compute_input_edit(old: &[u8], new: &[u8]) -> InputEdit {
    let (start_byte, old_end_byte, new_end_byte) = compute_edit_span(old, new);
    let start_position = point_at_byte(old, start_byte);
    let old_end_position = advance_point(start_position, &old[start_byte..old_end_byte]);
    let new_end_position = advance_point(start_position, &new[start_byte..new_end_byte]);
    InputEdit {
        start_byte,
        old_end_byte,
        new_end_byte,
        start_position,
        old_end_position,
        new_end_position,
    }
}

pub static TEXT_STORE: OnceLock<Arc<Mutex<TextStore>>> = OnceLock::new();

pub fn init_text_store() {
    _ = TEXT_STORE.set(Arc::new(Mutex::new(TextStore::new())));
}

pub fn with_document_and_tree<R>(uri: &Url, f: impl FnOnce(&str, &Tree) -> R) -> Option<R> {
    let mut store = TEXT_STORE
        .get()
        .expect("text store not initialized")
        .lock()
        .expect("text store mutex poisoned");
    store.with_document_and_tree(uri.as_str(), f)
}

/// Find the start and end indices of a word inside the given line
/// Borrowed from RLS
fn find_word_at_pos(line: &str, col: usize) -> (usize, usize) {
    if line.is_ascii() {
        let bytes = line.as_bytes();
        let is_ident_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';

        let mut start = col.min(bytes.len());
        while start > 0 && is_ident_byte(bytes[start - 1]) {
            start -= 1;
        }

        let mut end = col;
        let mut j = col;
        while j < bytes.len() {
            if !is_ident_byte(bytes[j]) {
                end = j;
                break;
            }
            j += 1;
        }

        return (start, end);
    }

    let is_ident_char = |c: char| c.is_alphanumeric() || c == '_' || c == '-';

    let start = line
        .chars()
        .enumerate()
        .take(col)
        .filter(|&(_, c)| !is_ident_char(c))
        .last()
        .map(|(i, _)| i + 1)
        .unwrap_or(0);

    let end = line
        .chars()
        .enumerate()
        .skip(col)
        .find(|&(_, c)| !is_ident_char(c))
        .map(|(i, _)| i)
        .unwrap_or(col);

    (start, end)
}

pub fn get_word_from_pos_params(pos_params: &TextDocumentPositionParams) -> anyhow::Result<String> {
    let uri = &pos_params.text_document.uri;
    let line = pos_params.position.line as usize;
    let col = pos_params.position.character as usize;

    let store = TEXT_STORE
        .get()
        .expect("text store not initialized")
        .lock()
        .expect("text store mutex poisoned");

    match store.get_text(uri.as_str()) {
        Some(text) => {
            let line_conts = match text.lines().nth(line) {
                Some(conts) => conts,
                None => {
                    return Err(anyhow::anyhow!(
                        "get_word_from_pos_params Failed to get word under cursor"
                    ));
                }
            };
            let (start, end) = find_word_at_pos(line_conts, col);
            Ok(String::from(&line_conts[start..end]))
        }
        None => Err(anyhow::anyhow!(
            "get_word_from_pos_params Failed to get word under cursor"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{advance_point, compute_edit_span, find_word_at_pos, point_at_byte, TextStore};
    use tree_sitter::Parser;

    fn fresh_parse_sexp(text: &str) -> String {
        let mut parser = Parser::new();
        parser
            .set_language(tree_sitter_html::language())
            .expect("could not load html grammar");
        parser
            .parse(text, None)
            .expect("parse failed")
            .root_node()
            .to_sexp()
    }

    fn reference_find_word_at_pos(line: &str, col: usize) -> (usize, usize) {
        let is_ident_char = |c: char| c.is_alphanumeric() || c == '_' || c == '-';

        let start = line
            .chars()
            .enumerate()
            .take(col)
            .filter(|&(_, c)| !is_ident_char(c))
            .last()
            .map(|(i, _)| i + 1)
            .unwrap_or(0);

        let end = line
            .chars()
            .enumerate()
            .skip(col)
            .find(|&(_, c)| !is_ident_char(c))
            .map(|(i, _)| i)
            .unwrap_or(col);

        (start, end)
    }

    #[test]
    fn test_compute_edit_span_invariants_and_edges() {
        let long_prefix = "<div>".repeat(25);
        let long_suffix = "</div>".repeat(25);
        let long_old = format!("{long_prefix}<span hx-swap=\"\"></span>{long_suffix}");
        let long_new = format!("{long_prefix}<span hx-swap=\"innerHTML\"></span>{long_suffix}");

        let cases = vec![
            ("", ""),
            ("", "abc"),
            ("abc", ""),
            ("abc", "abc"),
            ("aaa", "aa"),
            ("aa", "aaa"),
            ("aaaa", "aa"),
            ("ab", "ba"),
            ("a\nb\nc", "a\nX\nY\nc"),
            (long_old.as_str(), long_new.as_str()),
            (long_new.as_str(), long_old.as_str()),
        ];

        for (old, new) in cases {
            let ob = old.as_bytes();
            let nb = new.as_bytes();
            let (s, oe, ne) = compute_edit_span(ob, nb);

            assert!(
                s <= oe && oe <= ob.len(),
                "bad old bounds for {old:?} -> {new:?}"
            );
            assert!(
                s <= ne && ne <= nb.len(),
                "bad new bounds for {old:?} -> {new:?}"
            );
            assert_eq!(ob.len() - oe, nb.len() - ne);
            assert_eq!(&ob[..s], &nb[..s]);
            assert_eq!(&ob[oe..], &nb[ne..]);

            if old == new {
                assert_eq!((s, oe, ne), (ob.len(), ob.len(), nb.len()));
            }
            assert_eq!(
                advance_point(point_at_byte(ob, s), &ob[s..oe]),
                point_at_byte(ob, oe)
            );
            assert_eq!(
                advance_point(point_at_byte(nb, s), &nb[s..ne]),
                point_at_byte(nb, ne)
            );
        }

        assert_eq!(compute_edit_span(b"aaa", b"aa"), (2, 3, 2));
        assert_eq!(compute_edit_span(b"aa", b"aaa"), (2, 2, 3));
    }

    #[test]
    fn test_incremental_parse_matches_fresh_parse() {
        let mut store = TextStore::new();
        let uri = "file:///incremental.html".to_string();

        let mut large_v1 = String::from("<html><body>\n");
        for i in 0..120 {
            large_v1.push_str(&format!(
                "  <div id=\"row-{i}\" hx-get=\"/item/{i}\" hx-swap=\"innerHTML\">Row {i}</div>\n"
            ));
        }
        large_v1.push_str("</body></html>\n");
        let large_v2 = large_v1.replacen("hx-swap=\"innerHTML\"", "hx-swap=\"outerHTML\"", 1);
        let large_v3 = large_v2.replace(
            "Row 119",
            "Row 119 edited\n  <span hx-target=\"this\"></span>",
        );

        let sequence = vec![
            "<div hx-swap=\"\"></div>".to_string(),
            // No-op edit (identical text)
            "<div hx-swap=\"\"></div>".to_string(),
            // Insertion inside attribute value
            "<div hx-swap=\"innerHTML\"></div>".to_string(),
            // Deletion
            "<div hx-swap=\"inner\"></div>".to_string(),
            // Replacement
            "<div hx-target=\"closest\"></div>".to_string(),
            // Repeated-character edits
            "<div data-x=\"aaa\"></div>".to_string(),
            "<div data-x=\"aa\"></div>".to_string(),
            "<div data-x=\"aaa\"></div>".to_string(),
            // Multi-line edit
            "<div>\n  <span hx-get=\"/a\">\n    hello\n  </span>\n</div>".to_string(),
            "<div>\n  <span hx-post=\"/b\" hx- >\n    world\n  </span>\n</div>".to_string(),
            // Multi-byte UTF-8 edits (shared leading bytes)
            "<div title=\"é\" hx-swap=\"\">😀</div>".to_string(),
            "<div title=\"è\" hx-swap=\"none\">😁</div>".to_string(),
            // Large multi-line document edits
            large_v1,
            large_v2,
            large_v3,
        ];

        for text in sequence {
            store.insert(uri.clone(), text.clone());
            let inc_sexp = store
                .with_document_and_tree(&uri, |stored_text, tree| {
                    assert_eq!(stored_text, text);
                    tree.root_node().to_sexp()
                })
                .expect("document should exist");
            assert_eq!(inc_sexp, fresh_parse_sexp(&text));
        }
    }

    #[test]
    fn test_find_word_at_pos_matches_reference() {
        let lines = [
            "",
            "hx-target",
            "<div hx-target=\"next\"></div>",
            "   ",
            "a b",
            "  hx_foo-123  bar",
            "é hx-target=\"next\"",
            "😀 hx-swap=\"innerHTML\"",
        ];

        for line in lines {
            let max_col = line.chars().count() + 3;
            for col in 0..=max_col {
                assert_eq!(
                    find_word_at_pos(line, col),
                    reference_find_word_at_pos(line, col),
                    "mismatch for line={line:?}, col={col}"
                );
            }
        }
    }
}
