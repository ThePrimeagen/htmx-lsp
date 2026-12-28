use crate::tree_sitter_querier::{
    query_attr_keys_for_completion, query_attr_values_for_completion,
};
use log::{debug, error};
use lsp_types::TextDocumentPositionParams;
use tree_sitter::{Node, Point};

use crate::text_store::with_document_and_tree;

#[derive(Debug, Clone, PartialEq)]
pub enum Position {
    AttributeName(String),
    AttributeValue { name: String, value: String },
}

// TODO: remove if not used
#[allow(dead_code)]
fn get_text(node: Node<'_>, source: &str) -> String {
    node.utf8_text(source.as_bytes())
        .expect("getting text should never fail")
        .to_string()
}

// TODO: remove if not used
#[allow(dead_code)]
fn get_attribute_name_and_value(node: Node<'_>, source: &str) -> Option<Position> {
    let value = get_text(node, source);
    let name = get_text(node.prev_named_sibling()?, source);

    Some(Position::AttributeValue { name, value })
}

// TODO: remove if not used
#[allow(dead_code)]
fn create_attribute(node: Node<'_>, source: &str) -> Option<Position> {
    match node.kind() {
        "\"" => return create_attribute(node.parent()?, source),
        "=" => return create_attribute(node.parent()?, source),
        "attribute" => {
            return None;
        }

        "attribute_name" => {
            return Some(Position::AttributeName(get_text(node, source)));
        }

        "quoted_attribute_value" => {
            return get_attribute_name_and_value(node, source);
        }
        "attribute_value" => {
            if let Some(parent) = node.parent() {
                if parent.kind() == "quoted_attribute_value" {
                    return get_attribute_name_and_value(parent, source);
                } else {
                    return get_attribute_name_and_value(node, source);
                }
            } else {
                error!("why is there no parent??");
                todo!("should fix this issue");
            }
        }
        _ => {}
    };
    None
}

fn find_element_referent_to_current_node(node: Node<'_>) -> Option<Node<'_>> {
    debug!("node {:?}", node.to_sexp());
    if node.kind() == "element" || node.kind() == "fragment" {
        return Some(node);
    }

    find_element_referent_to_current_node(node.parent()?)
}

fn query_position(root: Node<'_>, source: &str, trigger_point: Point) -> Option<Position> {
    debug!("query_position root {:?}", root.to_sexp());
    let closest_node = root.descendant_for_point_range(trigger_point, trigger_point)?;
    debug!("query_position closest_node {:?}", closest_node.to_sexp());

    let element = find_element_referent_to_current_node(closest_node)?;

    let attr_completion = query_attr_keys_for_completion(element, source, trigger_point);

    if attr_completion.is_some() {
        return attr_completion;
    }

    query_attr_values_for_completion(element, source, trigger_point)
}

// TODO: remove if not used
#[allow(dead_code)]
fn get_position(root: Node<'_>, source: &str, row: usize, column: usize) -> Option<Position> {
    error!("get_position");

    let desc = root.descendant_for_point_range(Point { row, column }, Point { row, column })?;

    error!("get_position: desc {:?}", desc);

    create_attribute(desc, source)
}

pub fn get_position_from_lsp_completion(
    text_params: TextDocumentPositionParams,
) -> Option<Position> {
    error!("get_position_from_lsp_completion");
    let pos = text_params.position;
    error!("get_position_from_lsp_completion: pos {:?}", pos);
    let trigger_point = Point::new(pos.line as usize, pos.character as usize);

    with_document_and_tree(&text_params.text_document.uri, |text, tree| {
        error!("get_position_from_lsp_completion: text {}", text);
        query_position(tree.root_node(), text, trigger_point)
    })?
}

#[cfg(test)]
mod tests {
    use super::{get_position, query_position, Position};
    use tree_sitter::{Parser, Point};

    fn prepare_tree(text: &str) -> tree_sitter::Tree {
        let language = tree_sitter_html::language();
        let mut parser = Parser::new();

        parser
            .set_language(language)
            .expect("could not load html grammer");

        parser.parse(text, None).expect("not to fail")
    }

    #[test]
    fn test_it_suggests_attr_names_when_starting_tag() {
        let text = r##"<div hx- ></div>"##;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 8));
        // Fixes issue with not suggesting hx-* attributes
        // let expected = get_position(tree.root_node(), text, 0, 8);
        // assert_eq!(matches, expected);
        assert_eq!(matches, Some(Position::AttributeName("hx-".to_string())));
    }

    #[test]
    fn test_it_does_not_suggest_when_quote_not_initiated() {
        let text = r##"<div hx-swap= ></div>"##;

        let tree = prepare_tree(text);

        let expected = get_position(tree.root_node(), text, 0, 13);
        let matches = query_position(tree.root_node(), text, Point::new(0, 13));

        assert_eq!(matches, expected);
        assert_eq!(matches, None);
    }

    #[test]
    fn test_it_suggests_attr_values_when_starting_quote_value() {
        let text = r#"<div hx-swap=" ></div>"#;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 14));

        // The new implementation doesn't return incomplete tags as value :)
        // let expected = get_position(tree.root_node(), text, 0, 14);
        // assert_eq!(matches, expected);
        assert_eq!(
            matches,
            Some(Position::AttributeValue {
                name: "hx-swap".to_string(),
                value: "".to_string()
            })
        );
    }

    #[test]
    fn test_it_suggests_attr_values_when_open_and_closed_quotes() {
        let text = r#"<div hx-swap=""></div>"#;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 14));

        assert_eq!(
            matches,
            Some(Position::AttributeValue {
                name: "hx-swap".to_string(),
                value: "".to_string()
            })
        );
    }

    #[test]
    fn test_it_suggests_attr_values_once_opening_quotes_in_between_tags() {
        let text = r#"<div id="fa" hx-swap="hx-swap" hx-swap="hx-swap">
      <span hx-target="
      <button>Click me</button>
    </div>
    "#;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(1, 23));

        // The new implementation doesn't return incomplete tags as value :)
        // let expected = get_position(tree.root_node(), text, 1, 16);
        // assert_eq!(matches, expected);
        assert_eq!(
            matches,
            Some(Position::AttributeValue {
                name: "hx-target".to_string(),
                value: "".to_string()
            })
        );
    }

    #[test]
    fn test_it_suggests_attr_names_for_incomplete_attr_in_between_tags() {
        let text = r#"<div id="fa" hx-target="this" hx-swap="hx-swap">
      <span hx-
      <button>Click me</button>
    </div>
    "#;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(1, 14));

        assert_eq!(matches, Some(Position::AttributeName("hx-".to_string())));
    }

    #[test]
    fn test_it_matches_more_than_one_attribute() {
        let text = r#"<div hx-get="/foo" hx-target="this" hx- ></div>"#;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 39));

        assert_eq!(matches, Some(Position::AttributeName("hx-".to_string())));
    }

    #[test]
    fn test_it_suggests_attr_value_when_attr_is_empty_and_in_between_attributes() {
        let text = r##"<div hx-get="/foo" hx-target="" hx-swap="#swap"></div>
    "##;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 30));

        assert_eq!(
            matches,
            Some(Position::AttributeValue {
                name: "hx-target".to_string(),
                value: "".to_string()
            })
        );
    }

    #[test]
    fn test_it_suggests_attr_values_for_incoplete_quoted_attr_when_in_between_attributes() {
        let text = r##"<div hx-get="/foo" hx-target=" hx-swap="#swap"></div>"##;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 30));

        assert_eq!(
            matches,
            Some(Position::AttributeValue {
                name: "hx-target".to_string(),
                value: "".to_string()
            })
        );
    }

    #[test]
    fn test_it_suggests_attr_names_for_incoplete_quoted_value_in_between_attributes() {
        let text = r##"<div hx-get="/foo" hx- hx-swap="#swap"></div>
        <span class="foo" />"##;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 22));

        assert_eq!(matches, Some(Position::AttributeName("hx-".to_string())));
    }

    #[test]
    fn test_it_suggests_attribute_keys_when_half_completeded() {
        let text = r##"<div hx-get="/foo" hx-t hx-swap="#swap"></div>
        <span class="foo" />"##;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 23));

        assert_eq!(matches, Some(Position::AttributeName("hx-t".to_string())));
    }

    #[test]
    fn test_it_suggests_values_for_already_filled_attributes() {
        let text = r##"<div hx-get="/foo" hx-target="find " hx-swap="#swap"></div>"##;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 35));

        assert_eq!(
            matches,
            Some(Position::AttributeValue {
                name: "hx-target".to_string(),
                value: "".to_string()
            })
        );
    }

    #[test]
    fn test_it_does_not_suggest_when_cursor_isnt_within_a_htmx_attribute() {
        let text = r#"<div hx-get="/foo"  class="p-4" ></div>"#;

        let tree = prepare_tree(text);

        let matches = query_position(tree.root_node(), text, Point::new(0, 19));

        assert_eq!(matches, None);
    }

    #[test]
    fn test_query_position_multi_attr_last_capture_and_incomplete_quotes() {
        // Multiple hx-* attributes before cursor: last capture before trigger_point wins.
        let text = r#"<div hx-get="/a" hx-target="this" hx-swap="inner"></div>"#;
        let tree = prepare_tree(text);
        assert_eq!(
            query_position(tree.root_node(), text, Point::new(0, 45)),
            Some(Position::AttributeValue {
                name: "hx-swap".to_string(),
                value: "".to_string(),
            })
        );
        // Cursor at/after closing quote of non-empty attribute returns None.
        assert_eq!(
            query_position(tree.root_node(), text, Point::new(0, 49)),
            None
        );

        // Key-value separator `=` without quote after earlier hx-* attribute returns None.
        let eq_text = r#"<div hx-get="/a" hx-swap= ></div>"#;
        let eq_tree = prepare_tree(eq_text);
        assert_eq!(
            query_position(eq_tree.root_node(), eq_text, Point::new(0, 25)),
            None
        );

        // Incomplete opening quote after earlier hx-* attribute returns the second attr name.
        let open_text = r#"<div hx-get="/a" hx-swap=" ></div>"#;
        let open_tree = prepare_tree(open_text);
        assert_eq!(
            query_position(open_tree.root_node(), open_text, Point::new(0, 26)),
            Some(Position::AttributeValue {
                name: "hx-swap".to_string(),
                value: "".to_string(),
            })
        );
    }

    #[test]
    fn test_incremental_completion_via_text_store() {
        use super::get_position_from_lsp_completion;
        use crate::text_store::{init_text_store, TEXT_STORE};
        use lsp_types::{
            Position as LspPosition, TextDocumentIdentifier, TextDocumentPositionParams, Url,
        };

        init_text_store();
        let uri_str = "file:///incremental_completion_test.html";
        let uri = Url::parse(uri_str).expect("valid url");

        let make_params = |line: u32, character: u32| TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: LspPosition::new(line, character),
        };

        let store = TEXT_STORE.get().expect("text store initialized");
        store
            .lock()
            .expect("lock")
            .insert(uri_str.to_string(), r#"<div hx- ></div>"#.to_string());
        assert_eq!(
            get_position_from_lsp_completion(make_params(0, 8)),
            Some(Position::AttributeName("hx-".to_string()))
        );

        // Incremental edit into empty quoted attribute value.
        store
            .lock()
            .expect("lock")
            .insert(uri_str.to_string(), r#"<div hx-swap=""></div>"#.to_string());
        assert_eq!(
            get_position_from_lsp_completion(make_params(0, 14)),
            Some(Position::AttributeValue {
                name: "hx-swap".to_string(),
                value: "".to_string(),
            })
        );

        // Identical-text no-op update preserves cached AST and completion result.
        store
            .lock()
            .expect("lock")
            .insert(uri_str.to_string(), r#"<div hx-swap=""></div>"#.to_string());
        assert_eq!(
            get_position_from_lsp_completion(make_params(0, 14)),
            Some(Position::AttributeValue {
                name: "hx-swap".to_string(),
                value: "".to_string(),
            })
        );
    }
}
