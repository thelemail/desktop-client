use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;

use super::rules::{self, MoveProblem, NameProblem};
use super::seal::{self, Meta};
use super::tree::{self, CollectionEntry, CollectionNode};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    id: String,
    kind: String,
    parent_id: Option<String>,
    position: f64,
    name: String,
    color: Option<String>,
    favorite: bool,
    sealed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(flatten)]
    node: Node,
    depth: usize,
    path: String,
}

impl Node {
    fn native(&self) -> CollectionNode {
        CollectionNode {
            id: self.id.clone(),
            kind: self.kind.clone().into(),
            parent_id: self.parent_id.clone(),
            position: self.position,
            name: self.name.clone(),
            color: self.color.clone(),
            favorite: self.favorite,
            sealed: self.sealed,
        }
    }
}

impl Entry {
    fn native(&self) -> CollectionEntry {
        CollectionEntry {
            node: self.node.native(),
            depth: self.depth,
            path: self.path.clone(),
        }
    }
}

fn nodes(list: &[Node]) -> Vec<CollectionNode> {
    list.iter().map(Node::native).collect()
}

fn entries(list: &[Entry]) -> Vec<CollectionEntry> {
    list.iter().map(Entry::native).collect()
}

fn ids(list: Vec<&CollectionEntry>) -> Vec<String> {
    list.into_iter().map(|e| e.node.id.clone()).collect()
}

fn strings(v: &Value) -> Vec<String> {
    serde_json::from_value(v.clone()).expect("string list")
}

fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../fixtures/collections/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect(&path)).expect(&path)
}

#[derive(Deserialize)]
struct OrderCase {
    nodes: Vec<Node>,
    entries: Vec<Entry>,
}

#[test]
fn trees_order_like_the_web() {
    let fx = fixture("tree.json");
    let cases: Vec<OrderCase> = serde_json::from_value(fx["order"].clone()).unwrap();
    for case in cases {
        let got = tree::order_tree(&nodes(&case.nodes));
        assert_eq!(got, entries(&case.entries));
    }
}

#[test]
fn tree_walks_match_the_web() {
    let fx = fixture("tree.json");
    let first: Vec<OrderCase> = serde_json::from_value(fx["order"].clone()).unwrap();
    let raw = nodes(&first[0].nodes);
    let ordered = entries(&first[0].entries);
    let links = || raw.iter().map(|n| (n.id.as_str(), n.parent_id.as_deref()));

    for case in fx["visible"].as_array().unwrap() {
        let expanded: HashSet<String> = strings(&case["expanded"]).into_iter().collect();
        assert_eq!(
            ids(tree::visible_entries(&ordered, &expanded)),
            strings(&case["ids"]),
            "{expanded:?}"
        );
    }
    for case in fx["ancestors"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert_eq!(
            tree::ancestor_ids(&ordered, id),
            strings(&case["ids"]),
            "{id}"
        );
    }
    for case in fx["siblings"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert_eq!(
            tree::sibling_ids(&ordered, id),
            strings(&case["ids"]),
            "{id}"
        );
    }
    for case in fx["children"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert_eq!(tree::child_ids(&raw, id), strings(&case["ids"]), "{id}");
    }
    for case in fx["subtree"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert_eq!(
            tree::subtree_ids(links(), id),
            strings(&case["ids"]),
            "{id}"
        );
    }
    for case in fx["nextPosition"].as_array().unwrap() {
        let parent = case["parentId"].as_str();
        assert_eq!(
            tree::next_position(&raw, parent),
            case["position"].as_f64().unwrap(),
            "{parent:?}"
        );
    }
    for case in fx["moveAmongSiblings"].as_array().unwrap() {
        assert_eq!(
            tree::move_among_siblings(
                &strings(&case["ids"]),
                case["id"].as_str().unwrap(),
                case["toIndex"].as_i64().unwrap()
            ),
            strings(&case["result"]),
            "{case}"
        );
    }
}

#[test]
fn the_find_filter_matches_the_web() {
    let fx = fixture("tree.json");
    let list: Vec<Entry> = serde_json::from_value(fx["filter"]["entries"].clone()).unwrap();
    let list = entries(&list);
    for case in fx["filter"]["cases"].as_array().unwrap() {
        let query = case["query"].as_str().unwrap();
        assert_eq!(
            ids(tree::filter_entries(&list, query)),
            strings(&case["ids"]),
            "{query:?}"
        );
    }
}

fn name_problem(value: &Value) -> Option<NameProblem> {
    match value.as_str()? {
        "empty" => Some(NameProblem::Empty),
        "too_long" => Some(NameProblem::TooLong),
        "slash" => Some(NameProblem::Slash),
        "duplicate" => Some(NameProblem::Duplicate),
        other => panic!("name problem {other}"),
    }
}

fn move_problem(value: &Value) -> Option<MoveProblem> {
    match value.as_str()? {
        "inside" => Some(MoveProblem::Inside),
        "missing" => Some(MoveProblem::Missing),
        "too_deep" => Some(MoveProblem::TooDeep),
        "duplicate" => Some(MoveProblem::Duplicate),
        other => panic!("move problem {other}"),
    }
}

#[test]
fn rules_match_the_web() {
    let fx = fixture("rules.json");
    assert_eq!(fx["maxName"], rules::MAX_COLLECTION_NAME);
    assert_eq!(fx["maxDepth"], rules::MAX_COLLECTION_DEPTH);
    let list: Vec<Node> = serde_json::from_value(fx["nodes"].clone()).unwrap();
    let list = nodes(&list);

    for case in fx["fold"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert_eq!(
            rules::fold_name(name),
            case["folded"].as_str().unwrap(),
            "{name:?}"
        );
    }
    for case in fx["names"].as_array().unwrap() {
        let kind = case["kind"].as_str().unwrap().to_owned().into();
        assert_eq!(
            rules::name_problem(
                &list,
                &kind,
                case["parentId"].as_str(),
                case["name"].as_str().unwrap(),
                case["selfId"].as_str()
            ),
            name_problem(&case["problem"]),
            "{case}"
        );
    }
    for case in fx["levels"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert_eq!(
            rules::level_of(&list, id),
            case["level"].as_u64().unwrap() as usize,
            "{id}"
        );
        assert_eq!(
            rules::height_of(&list, id),
            case["height"].as_u64().unwrap() as usize,
            "{id}"
        );
    }
    for case in fx["moves"].as_array().unwrap() {
        assert_eq!(
            rules::move_problem(
                &list,
                case["id"].as_str().unwrap(),
                case["parentId"].as_str()
            ),
            move_problem(&case["problem"]),
            "{case}"
        );
    }
    for case in fx["ambiguous"].as_array().unwrap() {
        let names = strings(&case["names"]);
        let mut got: Vec<String> = rules::ambiguous_names(names.iter().map(String::as_str))
            .into_iter()
            .collect();
        got.sort();
        assert_eq!(got, strings(&case["folded"]), "{names:?}");
    }
}

fn meta(value: &Value) -> Option<Meta> {
    let value = value.as_object()?;
    Some(Meta {
        name: value["name"].as_str().unwrap().to_owned(),
        color: value["color"].as_str().map(str::to_owned),
        favorite: value.get("favorite").and_then(Value::as_bool) == Some(true),
    })
}

#[test]
fn sealed_meta_encodes_and_opens_like_the_web() {
    let fx = fixture("seal.json");
    assert_eq!(fx["version"], seal::META_SCHEMA_VERSION);
    for case in fx["sealed"].as_array().unwrap() {
        let m = meta(&case["meta"]).unwrap();
        assert_eq!(
            String::from_utf8(seal::encode_meta(&m)).unwrap(),
            case["plaintext"].as_str().unwrap()
        );
        assert_eq!(case["metaSchemaVersion"], seal::META_SCHEMA_VERSION);
    }
    for case in fx["opened"].as_array().unwrap() {
        let plaintext = case["plaintext"].as_str().unwrap();
        assert_eq!(
            seal::parse_meta(plaintext.as_bytes()),
            meta(&case["meta"]),
            "{plaintext}"
        );
    }
}
