// See: https://tree-sitter.github.io/tree-sitter/using-parsers#query-syntax

use std::{cell::RefCell, sync::OnceLock};

use log::{debug, error};
use tree_sitter::{Node, Point, Query, QueryCursor};

use crate::tree_sitter::Position;

// If error char is "=" means the key name is completed and the cursor is
// at the "=" but no quote, so we shouldn't suggest yet eg <div hx-foo=|>
const KEY_VALUE_SEPARATOR: &str = "=";

const ATTR_KEYS_QUERY_STR: &str = r#"
    (
        [
            (_ 
                (tag_name) 

                (_)*

                (attribute (attribute_name) @attr_name) @complete_match

                (#eq? @attr_name @complete_match)
            )

            (_ 
              (tag_name) 

              (attribute (attribute_name)) 

              (ERROR)
            ) @unfinished_tag
        ]

        (#match? @attr_name "hx-.*")
    )"#;

const ATTR_VALUES_QUERY_STR: &str = r#"(
        [
          (ERROR 
            (tag_name) 

            (attribute_name) @attr_name 
            (_)
          ) @open_quote_error

          (_ 
            (tag_name) 

            (attribute 
              (attribute_name) @attr_name
              (_)
            ) @last_item

            (ERROR) @error_char
          )

          (_
            (tag_name) 

            (attribute 
              (attribute_name) @attr_name
              (quoted_attribute_value) @quoted_attr_value

              (#eq? @quoted_attr_value "\"\"")
            ) @empty_attribute
          )

          (_
            (tag_name) 

            (attribute 
              (attribute_name) @attr_name
              (quoted_attribute_value (attribute_value) @attr_value)

              ) @non_empty_attribute 
          )
        ]

        (#match? @attr_name "hx-.*")
    )"#;

struct AttrKeysQuery {
    query: Query,
    attr_name_idx: u32,
    unfinished_tag_idx: u32,
}

struct AttrValuesQuery {
    query: Query,
    attr_name_idx: u32,
    open_quote_error_idx: u32,
    empty_attribute_idx: u32,
    error_char_idx: u32,
    non_empty_attribute_idx: u32,
}

#[derive(Default)]
struct AttrKeyCaptures<'a> {
    attr_name: Option<Node<'a>>,
    has_unfinished_tag: bool,
}

#[derive(Default)]
struct AttrValueCaptures<'a> {
    attr_name: Option<Node<'a>>,
    has_open_quote_error: bool,
    has_empty_attribute: bool,
    error_char: Option<Node<'a>>,
    non_empty_attribute_end: Option<Point>,
}

static ATTR_KEYS_QUERY: OnceLock<AttrKeysQuery> = OnceLock::new();
static ATTR_VALUES_QUERY: OnceLock<AttrValuesQuery> = OnceLock::new();

thread_local! {
    static QUERY_CURSOR: RefCell<QueryCursor> = RefCell::new(QueryCursor::new());
}

fn attr_keys_query() -> &'static AttrKeysQuery {
    ATTR_KEYS_QUERY.get_or_init(|| {
        let query =
            Query::new(tree_sitter_html::language(), ATTR_KEYS_QUERY_STR).unwrap_or_else(|_| {
                panic!("get_position_by_query invalid query {ATTR_KEYS_QUERY_STR}")
            });
        let attr_name_idx = query
            .capture_index_for_name("attr_name")
            .expect("attr_name capture missing");
        let unfinished_tag_idx = query
            .capture_index_for_name("unfinished_tag")
            .expect("unfinished_tag capture missing");
        AttrKeysQuery {
            query,
            attr_name_idx,
            unfinished_tag_idx,
        }
    })
}

fn attr_values_query() -> &'static AttrValuesQuery {
    ATTR_VALUES_QUERY.get_or_init(|| {
        let query =
            Query::new(tree_sitter_html::language(), ATTR_VALUES_QUERY_STR).unwrap_or_else(|_| {
                panic!("get_position_by_query invalid query {ATTR_VALUES_QUERY_STR}")
            });
        let attr_name_idx = query
            .capture_index_for_name("attr_name")
            .expect("attr_name capture missing");
        let open_quote_error_idx = query
            .capture_index_for_name("open_quote_error")
            .expect("open_quote_error capture missing");
        let empty_attribute_idx = query
            .capture_index_for_name("empty_attribute")
            .expect("empty_attribute capture missing");
        let error_char_idx = query
            .capture_index_for_name("error_char")
            .expect("error_char capture missing");
        let non_empty_attribute_idx = query
            .capture_index_for_name("non_empty_attribute")
            .expect("non_empty_attribute capture missing");
        AttrValuesQuery {
            query,
            attr_name_idx,
            open_quote_error_idx,
            empty_attribute_idx,
            error_char_idx,
            non_empty_attribute_idx,
        }
    })
}

fn node_text<'a>(node: Node<'a>, source: &'a str, key: &str) -> &'a str {
    match node.utf8_text(source.as_bytes()) {
        Ok(value) => value,
        Err(_) => {
            error!("query_props capture.node.utf8_text failed {key}");
            ""
        }
    }
}

pub fn query_attr_keys_for_completion(
    node: Node<'_>,
    source: &str,
    trigger_point: Point,
) -> Option<Position> {
    let cached = attr_keys_query();
    let captures = QUERY_CURSOR.with(|cell| {
        let mut cursor = cell.borrow_mut();
        let mut captures = AttrKeyCaptures::default();

        // Only consider the captures that are within the range based on the
        // trigger point (cursor position)
        for m in cursor.matches(&cached.query, node, source.as_bytes()) {
            for capture in m.captures {
                if capture.node.start_position() <= trigger_point {
                    if capture.index == cached.attr_name_idx {
                        captures.attr_name = Some(capture.node);
                    } else if capture.index == cached.unfinished_tag_idx {
                        captures.has_unfinished_tag = true;
                    }
                }
            }
        }

        captures
    });

    let attr_name = captures.attr_name?;
    if captures.has_unfinished_tag {
        return None;
    }

    Some(Position::AttributeName(
        node_text(attr_name, source, "attr_name").to_owned(),
    ))
}

pub fn query_attr_values_for_completion(
    node: Node<'_>,
    source: &str,
    trigger_point: Point,
) -> Option<Position> {
    let cached = attr_values_query();
    let captures = QUERY_CURSOR.with(|cell| {
        let mut cursor = cell.borrow_mut();
        let mut captures = AttrValueCaptures::default();

        // Only consider the captures that are within the range based on the
        // trigger point (cursor position)
        for m in cursor.matches(&cached.query, node, source.as_bytes()) {
            for capture in m.captures {
                if capture.node.start_position() <= trigger_point {
                    if capture.index == cached.attr_name_idx {
                        captures.attr_name = Some(capture.node);
                    } else if capture.index == cached.open_quote_error_idx {
                        captures.has_open_quote_error = true;
                    } else if capture.index == cached.empty_attribute_idx {
                        captures.has_empty_attribute = true;
                    } else if capture.index == cached.error_char_idx {
                        captures.error_char = Some(capture.node);
                    } else if capture.index == cached.non_empty_attribute_idx {
                        captures.non_empty_attribute_end = Some(capture.node.end_position());
                    }
                }
            }
        }

        captures
    });

    let attr_name_node = captures.attr_name?;
    let attr_name = node_text(attr_name_node, source, "attr_name");

    debug!("query_attr_values_for_completion attr_name {:?}", attr_name);

    if captures.has_open_quote_error || captures.has_empty_attribute {
        return Some(Position::AttributeValue {
            name: attr_name.to_owned(),
            value: "".to_string(),
        });
    }

    if let Some(error_char) = captures.error_char {
        if node_text(error_char, source, "error_char") == KEY_VALUE_SEPARATOR {
            return None;
        }
    }

    if let Some(end_position) = captures.non_empty_attribute_end {
        if trigger_point >= end_position {
            return None;
        }
    }

    Some(Position::AttributeValue {
        name: attr_name.to_owned(),
        value: "".to_string(),
    })
}
