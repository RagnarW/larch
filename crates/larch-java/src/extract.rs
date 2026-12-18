//! The facts of one Java file, from its syntax only.

use crate::shape;
use larch_core::Member;
use larch_core::kind::{BODY, EXTENDS, FIELD, IMPLEMENTS, SIGNATURE};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::{Node, Parser};

/// The facts of one file. A file with a syntax error has only `error`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFacts {
    pub package: String,
    /// Single-type imports: `a.b.Thing`.
    pub imports: Vec<String>,
    /// Wildcard imports, without `.*`: `a.b`.
    pub wildcard_imports: Vec<String>,
    /// The types that hold the members of static imports: `a.b.Util` for `import static a.b.Util.run` and for
    /// `import static a.b.Util.*`.
    pub static_import_types: Vec<String>,
    /// The top-level types.
    pub types: Vec<TypeFacts>,
    /// A short text when the file does not parse.
    pub error: Option<String>,
}

/// The facts of one top-level type, with its nested, local and anonymous types.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeFacts {
    pub name: String,
    pub kind: String,
    /// Referenced names as written (`Thing`, `Outer.Inner`, `a.b.Thing`) → edge kinds.
    pub refs: BTreeMap<String, u8>,
    /// The simple names of the types that `new` creates.
    pub creates: BTreeSet<String>,
    /// The names of the nested types and type parameters declared anywhere in the type.
    pub local_names: BTreeSet<String>,
    /// The members that other types can see, by key (see [`shape::members`]).
    pub members: std::sync::Arc<BTreeMap<String, Member>>,
    /// A fingerprint of the code (see [`shape::body`]).
    pub body: String,
}

pub(crate) const TYPE_DECLARATIONS: [&str; 5] = [
    "class_declaration",
    "interface_declaration",
    "enum_declaration",
    "record_declaration",
    "annotation_type_declaration",
];

/// Declarations whose types are signature edges.
const MEMBER_DECLARATIONS: [&str; 4] = [
    "method_declaration",
    "constructor_declaration",
    "compact_constructor_declaration",
    "annotation_type_element_declaration",
];

/// Reads Java files. It keeps one parser, so one extractor serves one thread.
pub struct Extractor {
    parser: Parser,
}

impl Default for Extractor {
    fn default() -> Self {
        Self::new()
    }
}

/// The deepest syntax tree that is read. The walks of the tree recurse, so a deeper tree (thousands of nested brackets,
/// which a pull request can add to crash Larch) is a file that cannot be read. Deep generated code, such as a chain of
/// thousands of calls, stays below it. The parser threads have a stack for this depth ([`crate::PARSER_STACK`]).
pub const MAX_DEPTH: usize = 20_000;

/// The line (from 1) of a node deeper than [`MAX_DEPTH`], if there is one. It walks the tree with a cursor, with no
/// recursion.
fn too_deep(root: Node) -> Option<usize> {
    let mut cursor = root.walk();
    let mut depth = 0;
    loop {
        if depth > MAX_DEPTH {
            return Some(cursor.node().start_position().row + 1);
        }
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return None;
            }
            depth -= 1;
        }
    }
}

impl Extractor {
    pub fn new() -> Self {
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_java::LANGUAGE.into()).expect("the Java grammar fits the tree-sitter version");
        Self { parser }
    }

    pub fn extract(&mut self, source: &[u8]) -> FileFacts {
        let text = String::from_utf8_lossy(source);
        let src = text.as_bytes();
        let Some(tree) = self.parser.parse(src, None) else {
            return failed("the parser gave no result".into());
        };
        let root = tree.root_node();
        // Before any walk of the tree: the walks recurse, and a tree that is too deep would overflow the stack.
        if let Some(line) = too_deep(root) {
            return failed(format!("the code is nested more than {MAX_DEPTH} levels deep at line {line}"));
        }
        if root.has_error() {
            return failed(first_error(root));
        }
        let mut facts = FileFacts::default();
        for child in named_children(root) {
            match child.kind() {
                "package_declaration" => {
                    if let Some(name) = named_children(child).into_iter().find(|n| is_name(n.kind())) {
                        facts.package = dotted(name, src);
                    }
                }
                "import_declaration" => import(child, src, &mut facts),
                kind if TYPE_DECLARATIONS.contains(&kind) => facts.types.push(type_facts(child, src)),
                _ => {}
            }
        }
        facts
    }
}

fn failed(error: String) -> FileFacts {
    FileFacts { error: Some(error), ..FileFacts::default() }
}

fn first_error(root: Node) -> String {
    let node = Walk::new(root).nodes.into_iter().find(|n| n.is_error() || n.is_missing()).unwrap_or(root);
    let at = node.start_position();
    let what = if node.is_missing() { format!("missing {}", node.kind()) } else { "syntax error".to_string() };
    format!("{what} at line {}, column {}", at.row + 1, at.column + 1)
}

fn import(node: Node, src: &[u8], facts: &mut FileFacts) {
    let (mut is_static, mut asterisk, mut name) = (false, false, None);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "static" => is_static = true,
            "asterisk" => asterisk = true,
            kind if is_name(kind) => name = Some(dotted(child, src)),
            _ => {}
        }
    }
    let Some(name) = name else { return };
    if is_static {
        let holder =
            if asterisk { name } else { name.rsplit_once('.').map(|(h, _)| h.to_string()).unwrap_or_default() };
        facts.static_import_types.push(holder);
    } else if asterisk {
        facts.wildcard_imports.push(name);
    } else {
        facts.imports.push(name);
    }
}

fn type_facts(decl: Node, src: &[u8]) -> TypeFacts {
    let mut facts = TypeFacts {
        name: decl.child_by_field_name("name").map(|n| text(n, src)).unwrap_or_default(),
        kind: type_kind(decl),
        members: std::sync::Arc::new(shape::members(decl, src)),
        body: shape::body(decl, src),
        ..TypeFacts::default()
    };
    let tree = Walk::new(decl);
    for &node in &tree.nodes {
        match node.kind() {
            kind if TYPE_DECLARATIONS.contains(&kind) && node.id() != decl.id() => {
                if let Some(name) = node.child_by_field_name("name") {
                    facts.local_names.insert(text(name, src));
                }
            }
            "type_parameter" => {
                if let Some(name) = named_children(node).into_iter().find(|n| n.kind() == "type_identifier") {
                    facts.local_names.insert(text(name, src));
                }
            }
            "type_identifier" | "scoped_type_identifier" if is_reference(node, src, &tree) => {
                add(&mut facts.refs, dotted(node, src), kind_of(node, &tree));
            }
            // case Square(Side side): the type of a record pattern is an identifier, not a type.
            "record_pattern" => {
                if let Some(head) = named_children(node).into_iter().find(|n| is_name(n.kind())) {
                    add(&mut facts.refs, dotted(head, src), kind_of(head, &tree));
                }
            }
            "annotation" | "marker_annotation" => {
                if let Some(name) = node.child_by_field_name("name") {
                    add(&mut facts.refs, dotted(name, src), BODY);
                }
            }
            // Api.super.run() and Outer.this.x name a type, but they are not access through a type name.
            "method_invocation" | "field_access" if !names_super_or_this(node) && !tree.super_or_this_prefix(node) => {
                if let Some(scope) = node.child_by_field_name("object") {
                    static_access(scope, src, &tree, &mut facts.refs);
                }
            }
            "method_reference" => {
                if let Some(scope) = named_children(node).into_iter().next() {
                    static_access(scope, src, &tree, &mut facts.refs);
                }
            }
            "object_creation_expression" => {
                if let Some(created) = node.child_by_field_name("type") {
                    facts.creates.insert(simple_name(created, src));
                }
            }
            _ => {}
        }
    }
    facts
}

fn type_kind(decl: Node) -> String {
    match decl.kind() {
        "class_declaration" => {
            let modifiers = named_children(decl).into_iter().find(|n| n.kind() == "modifiers");
            let is_abstract = modifiers.is_some_and(|m| {
                let mut cursor = m.walk();
                m.children(&mut cursor).any(|c| c.kind() == "abstract")
            });
            if is_abstract { "abstract class" } else { "class" }
        }
        "interface_declaration" => "interface",
        "enum_declaration" => "enum",
        "record_declaration" => "record",
        "annotation_type_declaration" => "annotation",
        _ => "type",
    }
    .to_string()
}

/// A type node that names a type of its own: not the scope or the name part of a qualified type, not the name of a
/// type parameter, and not `var`.
fn is_reference(node: Node, src: &[u8], tree: &Walk) -> bool {
    if node.kind() == "type_identifier" && text(node, src) == "var" {
        return false;
    }
    let Some(parent) = tree.parent(node) else { return true };
    match parent.kind() {
        // a.b.Thing: the parts are not references of their own.
        "scoped_type_identifier" => false,
        "type_parameter" => false,
        // Outer<T>.Inner: Outer is the scope of Inner.
        "generic_type" => {
            let is_head = first_named(parent).is_some_and(|h| h.id() == node.id());
            let is_scope = tree.parent(parent).is_some_and(|g| {
                g.kind() == "scoped_type_identifier" && first_named(g).is_some_and(|s| s.id() == parent.id())
            });
            !(is_head && is_scope)
        }
        _ => true,
    }
}

/// The edge kind of a type reference, from where it is written.
fn kind_of(node: Node, tree: &Walk) -> u8 {
    // A type in the extends or implements list itself, not in its type arguments.
    let mut item = node;
    while let Some(parent) = tree.parent(item) {
        match parent.kind() {
            "generic_type" if first_named(parent).is_some_and(|h| h.id() == item.id()) => item = parent,
            "annotated_type" => item = parent,
            "superclass" => return EXTENDS,
            "type_list" => match tree.parent(parent).map(|p| p.kind()) {
                Some("super_interfaces") => return IMPLEMENTS,
                Some("extends_interfaces") => return EXTENDS,
                _ => break,
            },
            _ => break,
        }
    }
    tree.context(node)
}

/// The kind of a reference below a node of this kind: a body, a field, a signature (a member or a type declaration),
/// or none, when the reference takes the kind from the nodes above.
fn context_of(kind: &str) -> Option<u8> {
    if is_body(kind) {
        Some(BODY)
    } else if kind == "field_declaration" || kind == "constant_declaration" {
        Some(FIELD)
    } else if MEMBER_DECLARATIONS.contains(&kind) || TYPE_DECLARATIONS.contains(&kind) {
        Some(SIGNATURE)
    } else {
        None
    }
}

/// Node kinds that are code: an expression, a statement, or a part of one.
fn is_body(kind: &str) -> bool {
    kind.ends_with("_expression")
        || kind.ends_with("_statement")
        || matches!(
            kind,
            "block"
                | "constructor_body"
                | "local_variable_declaration"
                | "explicit_constructor_invocation"
                | "method_invocation"
                | "field_access"
                | "array_access"
                | "method_reference"
                | "class_literal"
                | "argument_list"
                | "array_initializer"
                | "dimensions_expr"
                | "switch_block"
                | "switch_block_statement_group"
                | "switch_rule"
                | "switch_label"
                | "guard"
                | "pattern"
                | "type_pattern"
                | "record_pattern"
                | "record_pattern_body"
                | "record_pattern_component"
                | "catch_clause"
                | "catch_formal_parameter"
                | "catch_type"
                | "finally_clause"
                | "resource_specification"
                | "resource"
        )
}

/// Access through a type name, `Util.run()` or `a.b.Util.run()`: a body reference to the type.
fn static_access(scope: Node, src: &[u8], tree: &Walk, refs: &mut BTreeMap<String, u8>) {
    match scope.kind() {
        "identifier" => {
            let name = text(scope, src);
            if name.chars().next().is_some_and(char::is_uppercase) {
                add(refs, name, BODY);
            }
        }
        // Only a short chain of names can be a type name: dotted() on each field access of a long chain (a.a.a...,
        // which a pull request can add) copied the chain again and again.
        "field_access" if tree.name_parts(scope) <= MAX_NAME_PARTS => {
            let name = dotted(scope, src);
            if is_qualified_type(&name) {
                add(refs, name, BODY);
            }
        }
        _ => {}
    }
}

/// The most parts of a name that can be a type name: no package and type have more.
const MAX_NAME_PARTS: usize = 64;

/// A method call or field access with `super` or `this` after its object: `Api.super.run()`, `Outer.this`.
fn names_super_or_this(node: Node) -> bool {
    let object = node.child_by_field_name("object").map(|o| o.id());
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|c| matches!(c.kind(), "super" | "this") && Some(c.id()) != object)
}

/// Lowercase parts, then one part that starts with a capital letter: `a.b.Thing`.
fn is_qualified_type(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    let Some((last, scope)) = parts.split_last() else { return false };
    let word = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    !scope.is_empty()
        && scope.iter().all(|p| p.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') && word(p))
        && last.starts_with(|c: char| c.is_ascii_uppercase())
        && word(last)
}

fn add(refs: &mut BTreeMap<String, u8>, name: String, kind: u8) {
    // No type name has more parts; the resolver costs the square of the parts of a name.
    if name.bytes().filter(|&b| b == b'.').count() >= MAX_NAME_PARTS {
        return;
    }
    *refs.entry(name).or_insert(0) |= kind;
}

/// The name of a type, an identifier or a field access as dotted text, without type arguments, annotations,
/// comments or white space: `Outer.Inner` for `Outer<T>.Inner`.
fn dotted(node: Node, src: &[u8]) -> String {
    match node.kind() {
        "identifier" | "type_identifier" => text(node, src),
        "generic_type" => first_named(node).map(|h| dotted(h, src)).unwrap_or_default(),
        "scoped_identifier" | "scoped_type_identifier" | "field_access" => {
            let parts: Vec<Node> = named_children(node).into_iter().filter(|n| !is_extra(n.kind())).collect();
            match (parts.first(), parts.last()) {
                (Some(scope), Some(name)) if parts.len() > 1 => format!("{}.{}", dotted(*scope, src), text(*name, src)),
                _ => text(node, src),
            }
        }
        _ => text(node, src).split_whitespace().collect(),
    }
}

/// The simple name of a type: `Inner` for `Outer.Inner<T>`.
fn simple_name(node: Node, src: &[u8]) -> String {
    match node.kind() {
        "generic_type" => first_named(node).map(|h| simple_name(h, src)).unwrap_or_default(),
        "scoped_type_identifier" => named_children(node).into_iter().last().map(|n| text(n, src)).unwrap_or_default(),
        "annotated_type" => named_children(node).into_iter().last().map(|n| simple_name(n, src)).unwrap_or_default(),
        _ => text(node, src),
    }
}

fn is_name(kind: &str) -> bool {
    matches!(kind, "identifier" | "scoped_identifier")
}

/// Comments and annotations, which can stand between the parts of a name.
fn is_extra(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment" | "annotation" | "marker_annotation")
}

pub(crate) fn text(node: Node, src: &[u8]) -> String {
    node.utf8_text(src).unwrap_or_default().to_string()
}

fn first_named(node: Node) -> Option<Node> {
    named_children(node).into_iter().find(|n| !is_extra(n.kind()))
}

pub(crate) fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// A type declaration and all nodes below it, in document order, with what a walk from the top knows of each node.
/// `Node::parent` in tree-sitter walks down from the root, so it costs the depth of the node; a loop of it on a chain
/// of thousands of calls (code that a pull request can add) took hours. Here each answer costs a lookup.
struct Walk<'t> {
    nodes: Vec<Node<'t>>,
    /// The parent of each node below the declaration, by node id.
    parents: HashMap<usize, Node<'t>>,
    /// The kind of a reference at each node, from the nearest node above it that sets one (see [`context_of`]).
    contexts: HashMap<usize, u8>,
    /// The nodes that are a part of the type name before `.super` or `.this`: `Api.Plain` in `Api.Plain.super.run()`.
    /// Such a node is the object of a field access or a call that names `super` or `this`, or that is one of them.
    prefixes: BTreeSet<usize>,
    /// The number of parts of each chain of field accesses down to an identifier (`a.b.Thing` has 3), at most
    /// [`MAX_NAME_PARTS`] + 1. A node that is no such chain has none.
    name_parts: HashMap<usize, usize>,
}

impl<'t> Walk<'t> {
    fn new(root: Node<'t>) -> Self {
        let mut walk = Walk {
            nodes: Vec::new(),
            parents: HashMap::new(),
            contexts: HashMap::new(),
            prefixes: BTreeSet::new(),
            name_parts: HashMap::new(),
        };
        let mut stack = vec![(root, BODY)];
        while let Some((node, context)) = stack.pop() {
            walk.nodes.push(node);
            walk.contexts.insert(node.id(), context);
            let below = context_of(node.kind()).unwrap_or(context);
            let object = node.child_by_field_name("object").map(|o| o.id());
            let chain = matches!(node.kind(), "field_access" | "method_invocation")
                && (names_super_or_this(node) || walk.prefixes.contains(&node.id()));
            let mut cursor = node.walk();
            let children: Vec<Node> = node.children(&mut cursor).collect();
            for &child in children.iter().rev() {
                walk.parents.insert(child.id(), node);
                if chain && Some(child.id()) == object {
                    walk.prefixes.insert(child.id());
                }
                stack.push((child, below));
            }
        }
        // From the end of the document order a node comes after the nodes below it: one pass counts each chain.
        for &node in walk.nodes.iter().rev() {
            let parts = match node.kind() {
                "identifier" => Some(1),
                "field_access" if node.child_by_field_name("field").is_some_and(|f| f.kind() == "identifier") => node
                    .child_by_field_name("object")
                    .and_then(|o| walk.name_parts.get(&o.id()))
                    .map(|n| (n + 1).min(MAX_NAME_PARTS + 1)),
                _ => None,
            };
            if let Some(parts) = parts {
                walk.name_parts.insert(node.id(), parts);
            }
        }
        walk
    }

    /// The parts of a chain of names (see [`Walk::name_parts`]); more than [`MAX_NAME_PARTS`] for no chain.
    fn name_parts(&self, node: Node<'t>) -> usize {
        self.name_parts.get(&node.id()).copied().unwrap_or(MAX_NAME_PARTS + 1)
    }

    fn parent(&self, node: Node<'t>) -> Option<Node<'t>> {
        self.parents.get(&node.id()).copied()
    }

    fn context(&self, node: Node<'t>) -> u8 {
        self.contexts.get(&node.id()).copied().unwrap_or(BODY)
    }

    fn super_or_this_prefix(&self, node: Node<'t>) -> bool {
        self.prefixes.contains(&node.id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(src: &str) -> FileFacts {
        Extractor::new().extract(src.as_bytes())
    }

    #[test]
    fn package_and_imports() {
        let f = facts("package a.b;\nimport c.D;\nimport e.*;\nimport static f.G.h;\nimport static i.J.*;\nclass X {}");
        assert_eq!(f.package, "a.b");
        assert_eq!(f.imports, ["c.D"]);
        assert_eq!(f.wildcard_imports, ["e"]);
        assert_eq!(f.static_import_types, ["f.G", "i.J"]);
        assert_eq!(f.types[0].name, "X");
    }

    #[test]
    fn code_nested_too_deep_is_an_error_and_no_crash() {
        let nested = |n: usize| format!("class A {{\n int f() {{ return {}1{}; }} }}", "(".repeat(n), ")".repeat(n));
        // Far below the limit, on the stack of a test thread: fine.
        assert!(facts(&nested(100)).error.is_none());
        // Over the limit: an error with the line, and no walk that recurses (this runs on the stack of a test thread).
        let f = facts(&nested(MAX_DEPTH + 10));
        assert!(f.types.is_empty());
        assert_eq!(f.error.as_deref(), Some("the code is nested more than 20000 levels deep at line 2"));
    }

    #[test]
    fn code_nested_just_below_the_limit_is_read_on_a_stack_of_the_parser_size() {
        // This thread has the stack of a parser thread; the contract test of 15000 levels checks that the parser
        // threads have it.
        let src = format!(
            "class A {{ int f() {{ return {}1{}; }} }}",
            "(".repeat(MAX_DEPTH - 20),
            ")".repeat(MAX_DEPTH - 20)
        );
        let f = std::thread::Builder::new()
            .stack_size(crate::PARSER_STACK)
            .spawn(move || facts(&src))
            .expect("a thread")
            .join()
            .expect("no overflow");
        assert_eq!(f.error, None);
        assert_eq!(f.types.len(), 1);
    }

    #[test]
    fn long_chains_and_deep_generics_take_linear_time() {
        // A loop of Node::parent took hours on the calls (about 1 s for 1000, 30 s for 2000, cubic), and dotted() on
        // each field access of the chains of fields took minutes (3 s for 4000, quadratic).
        let chain = format!("class A {{ String f(Object x) {{ return x{}; }} }}", ".toString()".repeat(5_000));
        let fields = format!("class C {{ Object f() {{ return a{}; }} }}", ".a".repeat(5_000));
        let mixed = format!("class D {{ Object f() {{ return x{}; }} }}", ".toString().a".repeat(2_500));
        let long_type = format!("class E {{ a{}.Thing t; }}", ".a".repeat(5_000));
        let generics = format!("class B {{ {}String{} g; }}", "java.util.List<".repeat(3_000), ">".repeat(3_000));
        let run = move || {
            let start = std::time::Instant::now();
            assert_eq!(facts(&chain).types.len(), 1);
            assert_eq!(facts(&fields).types.len(), 1);
            assert_eq!(facts(&mixed).types.len(), 1);
            assert!(facts(&long_type).types[0].refs.is_empty(), "no type name has 5000 parts");
            let f = facts(&generics);
            assert!(f.types[0].refs.contains_key("java.util.List"));
            start.elapsed()
        };
        // On the stack of a parser thread: the walk of a body recurses.
        let thread = std::thread::Builder::new().stack_size(crate::PARSER_STACK).spawn(run).expect("a thread");
        let elapsed = thread.join().expect("no panic");
        assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
    }

    #[test]
    fn a_syntax_error_gives_no_types() {
        let f = facts("package p;\nclass A { void f( { }\nclass B {}");
        assert!(f.types.is_empty());
        assert!(f.error.is_some_and(|e| e.contains("line")));
    }

    #[test]
    fn qualified_type_names() {
        assert!(is_qualified_type("a.b.Thing"));
        assert!(is_qualified_type("_a.Thing"));
        assert!(!is_qualified_type("Thing"));
        assert!(!is_qualified_type("Outer.Inner"));
        assert!(!is_qualified_type("a.b.thing"));
        assert!(!is_qualified_type("a.b().Thing"));
    }
}
