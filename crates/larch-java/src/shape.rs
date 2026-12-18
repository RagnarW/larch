//! What a change of a Java type is compared on: the members that other types can see, and a fingerprint of the
//! code. The rules are in `docs/plan.md` ("Java change rules").

use crate::extract::{TYPE_DECLARATIONS, named_children, text};
use larch_core::changes::{Fingerprint, Member};
use std::collections::BTreeMap;
use tree_sitter::Node;

/// The members of a top-level type and its nested types that other types can see, by key: `Owner#name(params)`
/// for a method, `Owner#<init>(params)` for a constructor, `Owner#name` for a field or an enum constant. The
/// owner of a member of a nested type is `Outer.Inner`.
pub fn members(decl: Node, src: &[u8]) -> BTreeMap<String, Member> {
    let mut out = BTreeMap::new();
    collect(decl, &name(decl, src), false, src, &mut out);
    out
}

/// A fingerprint of the code of a type, with its nested types. Comments and white space do not count, and neither
/// do the differences that give the same code: the order of annotations and keywords in modifiers, `int a[]`
/// against `int[] a`, a trailing comma in an initializer or an enum, an empty `;` member, `X()` against `X` for an
/// enum constant.
pub fn body(decl: Node, src: &[u8]) -> String {
    let mut fp = Fingerprint::default();
    emit(decl, src, &mut fp);
    fp.finish()
}

fn collect(decl: Node, owner: &str, hidden: bool, src: &[u8], out: &mut BTreeMap<String, Member>) {
    let is_interface = matches!(decl.kind(), "interface_declaration" | "annotation_type_declaration");
    let hidden = hidden || has_modifier(decl, "private");
    for member in body_members(decl) {
        let kind = member.kind();
        if TYPE_DECLARATIONS.contains(&kind) {
            collect(member, &format!("{owner}.{}", name(member, src)), hidden, src, out);
            continue;
        }
        if hidden || has_modifier(member, "private") {
            continue;
        }
        match kind {
            "method_declaration" => {
                let name = name(member, src);
                let params = params(member, src);
                let mut fp = Fingerprint::default();
                fp.write(&keywords(member, src));
                fp.write(&field_tokens(member, "type_parameters", src));
                fp.write(&declared_type(member, member, src));
                fp.write(&params);
                fp.write(&throws(member, src));
                let is_abstract = has_modifier(member, "abstract")
                    || (is_interface
                        && member.child_by_field_name("body").is_none()
                        && !has_modifier(member, "static")
                        && !has_modifier(member, "default"));
                out.insert(format!("{owner}#{name}({params})"), Member { name, fingerprint: fp.finish(), is_abstract });
            }
            "constructor_declaration" => {
                let params = params(member, src);
                let mut fp = Fingerprint::default();
                fp.write(&keywords(member, src));
                fp.write(&field_tokens(member, "type_parameters", src));
                fp.write(&params);
                fp.write(&throws(member, src));
                let name = constructor_name(owner);
                out.insert(format!("{owner}#<init>({params})"), Member { name, ..member_with(fp) });
            }
            "field_declaration" | "constant_declaration" => {
                let modifiers = keywords(member, src);
                for declarator in children_of_kind(member, "variable_declarator") {
                    let name = name(declarator, src);
                    let mut fp = Fingerprint::default();
                    fp.write(&modifiers);
                    fp.write(&declared_type(member, declarator, src));
                    out.insert(format!("{owner}#{name}"), Member { name, ..member_with(fp) });
                }
            }
            "annotation_type_element_declaration" => {
                let name = name(member, src);
                let default = member.child_by_field_name("value");
                let mut fp = Fingerprint::default();
                fp.write(&declared_type(member, member, src));
                fp.write(&default.map(|v| tokens(v, src)).unwrap_or_default());
                let is_abstract = default.is_none();
                out.insert(format!("{owner}#{name}()"), Member { name, fingerprint: fp.finish(), is_abstract });
            }
            _ => {}
        }
    }
    if hidden {
        return;
    }
    if decl.kind() == "enum_declaration" {
        for constant in
            decl.child_by_field_name("body").map(|b| children_of_kind(b, "enum_constant")).unwrap_or_default()
        {
            let name = name(constant, src);
            out.insert(format!("{owner}#{name}"), Member { name, fingerprint: "enum".into(), is_abstract: false });
        }
    }
    if decl.kind() == "record_declaration" {
        let components = decl.child_by_field_name("parameters").map(named_children).unwrap_or_default();
        let mut types = Vec::new();
        for component in components.into_iter().filter(|c| matches!(c.kind(), "formal_parameter" | "spread_parameter"))
        {
            let ty = param_type(component, src);
            let name = match component.kind() {
                "spread_parameter" => children_of_kind(component, "variable_declarator").first().map(|d| name(*d, src)),
                _ => Some(name(component, src)),
            }
            .unwrap_or_default();
            out.insert(format!("{owner}#{name}()"), Member { name, fingerprint: ty.clone(), is_abstract: false });
            types.push(ty);
        }
        let name = constructor_name(owner);
        let key = format!("{owner}#<init>([{}])", types.join(", "));
        out.insert(key, Member { name, fingerprint: "record".into(), is_abstract: false });
    }
}

fn member_with(fp: Fingerprint) -> Member {
    Member { fingerprint: fp.finish(), ..Member::default() }
}

/// `<init>:Inner` for a constructor of `Outer.Inner`.
fn constructor_name(owner: &str) -> String {
    format!("<init>:{}", owner.rsplit('.').next().unwrap_or(owner))
}

/// The declarations in the body of a type: members, nested types, and enum constants.
fn body_members(decl: Node) -> Vec<Node> {
    let Some(body) = decl.child_by_field_name("body") else { return Vec::new() };
    named_children(body)
        .into_iter()
        .flat_map(|n| if n.kind() == "enum_body_declarations" { named_children(n) } else { vec![n] })
        .filter(|n| !is_comment(n.kind()))
        .collect()
}

fn name(node: Node, src: &[u8]) -> String {
    node.child_by_field_name("name").map(|n| text(n, src)).unwrap_or_default()
}

fn modifiers(node: Node) -> Option<Node> {
    named_children(node).into_iter().find(|n| n.kind() == "modifiers")
}

fn has_modifier(node: Node, keyword: &str) -> bool {
    modifiers(node).is_some_and(|m| {
        let mut cursor = m.walk();
        m.children(&mut cursor).any(|c| c.kind() == keyword)
    })
}

/// The keywords of the modifiers, sorted, without annotations.
fn keywords(node: Node, src: &[u8]) -> String {
    let Some(m) = modifiers(node) else { return String::new() };
    let mut cursor = m.walk();
    let mut words: Vec<String> = m
        .children(&mut cursor)
        .filter(|c| !is_annotation(c.kind()) && !is_comment(c.kind()))
        .map(|c| text(c, src))
        .collect();
    words.sort();
    words.join(" ")
}

/// The parameter types, with `...` for a variable arity parameter: `int,String...`.
fn params(callable: Node, src: &[u8]) -> String {
    let params = callable.child_by_field_name("parameters").map(named_children).unwrap_or_default();
    params
        .into_iter()
        .filter_map(|p| match p.kind() {
            "formal_parameter" => Some(param_type(p, src)),
            "spread_parameter" => Some(format!("{}...", param_type(p, src))),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The type of a parameter, with the brackets after its name: `int[]` for `int a[]`. Without `...`.
fn param_type(param: Node, src: &[u8]) -> String {
    if param.kind() == "spread_parameter" {
        let ty =
            named_children(param).into_iter().find(|n| !matches!(n.kind(), "modifiers") && !is_annotation(n.kind()));
        return ty.map(|t| tokens(t, src)).unwrap_or_default();
    }
    declared_type(param, param, src)
}

/// The type of a declaration, with the brackets that `holder` has after the name (a method `int f()[]`, a variable
/// `int a[]`): the same text as `int[] f()` and `int[] a`.
fn declared_type(decl: Node, holder: Node, src: &[u8]) -> String {
    let mut out = field_tokens(decl, "type", src);
    if let Some(dims) = holder.child_by_field_name("dimensions") {
        out.push_str(&tokens(dims, src));
    }
    out
}

fn throws(node: Node, src: &[u8]) -> String {
    named_children(node).into_iter().find(|n| n.kind() == "throws").map(|t| tokens(t, src)).unwrap_or_default()
}

fn field_tokens(node: Node, field: &str, src: &[u8]) -> String {
    node.child_by_field_name(field).map(|n| tokens(n, src)).unwrap_or_default()
}

/// The tokens of a node, without comments, with one space between them.
/// The tokens of a node, without comments, in a compact form: a space only between two words, after a comma, and
/// around `&` and after `?` in bounds. `Map<String, List<int[]>>`, `? extends Number`.
fn tokens(node: Node, src: &[u8]) -> String {
    let mut parts = Vec::new();
    collect_tokens(node, src, &mut parts);
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$');
    let mut out = String::new();
    let mut prev: Option<&str> = None;
    for part in &parts {
        if let Some(p) = prev {
            let words = is_word(p.chars().last()) && is_word(part.chars().next());
            if words || p == "," || p == "&" || *part == "&" || (p == "?" && is_word(part.chars().next())) {
                out.push(' ');
            }
        }
        out.push_str(part);
        prev = Some(part);
    }
    out
}

fn collect_tokens(node: Node, src: &[u8], out: &mut Vec<String>) {
    if is_comment(node.kind()) {
        return;
    }
    if node.child_count() == 0 || is_literal(node.kind()) {
        out.push(text(node, src));
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_tokens(child, src, out);
    }
}

/// Adds the tokens of a node to the body fingerprint, in the form that does not depend on how the code is written.
fn emit(node: Node, src: &[u8], fp: &mut Fingerprint) {
    let kind = node.kind();
    if is_comment(kind) {
        return;
    }
    if node.child_count() == 0 || is_literal(kind) {
        fp.write(node.utf8_text(src).unwrap_or_default());
        return;
    }
    let children = {
        let mut cursor = node.walk();
        node.children(&mut cursor).collect::<Vec<_>>()
    };
    match kind {
        // Annotations first, then the keywords, each in source order.
        "modifiers" => emit_modifiers(node, &[], src, fp),
        // int f()[] is int[] f(), and int a[] as a parameter is int[] a.
        "method_declaration" | "annotation_type_element_declaration" | "formal_parameter" => {
            let ty = node.child_by_field_name("type").map(|t| t.id());
            let dims = node.child_by_field_name("dimensions");
            // <T> @A void f(): an annotation after the type parameters goes with the annotations of the modifiers.
            let late: Vec<&Node> = children.iter().filter(|c| is_annotation(c.kind())).collect();
            if !children.iter().any(|c| c.kind() == "modifiers") {
                late.iter().for_each(|a| emit(**a, src, fp));
            }
            for child in &children {
                if Some(child.id()) == dims.map(|d| d.id()) || is_annotation(child.kind()) {
                    continue;
                }
                if child.kind() == "modifiers" {
                    emit_modifiers(*child, &late, src, fp);
                    continue;
                }
                emit(*child, src, fp);
                if Some(child.id()) == ty
                    && let Some(d) = dims
                {
                    emit(d, src, fp);
                }
            }
        }
        "field_declaration" | "constant_declaration" | "local_variable_declaration" => {
            declarators(node, &children, src, fp)
        }
        // An empty `;` member is no member.
        "class_body" | "interface_body" | "annotation_type_body" => {
            children.iter().filter(|c| c.kind() != ";").for_each(|c| emit(*c, src, fp));
        }
        // The `;` after the constants counts only when members follow.
        "enum_body_declarations" => {
            let members: Vec<&Node> = children.iter().filter(|c| c.kind() != ";" && !is_comment(c.kind())).collect();
            if !members.is_empty() {
                fp.write(";");
                members.into_iter().for_each(|c| emit(*c, src, fp));
            }
        }
        "enum_body" | "array_initializer" | "element_value_array_initializer" => {
            // The kind of the next child that is not a comment, for each child, in one pass from the end: a search
            // from each child was quadratic on a long run of comments, which a pull request can add.
            let mut next = vec![None; children.len()];
            for i in (0..children.len().saturating_sub(1)).rev() {
                let after = children[i + 1].kind();
                next[i] = if is_comment(after) { next[i + 1] } else { Some(after) };
            }
            for (i, child) in children.iter().enumerate() {
                let trailing = child.kind() == "," && matches!(next[i], Some("}" | "enum_body_declarations"));
                if !trailing {
                    emit(*child, src, fp);
                }
            }
        }
        // X() is X.
        "enum_constant" => {
            let arguments = node.child_by_field_name("arguments");
            let empty = arguments.is_some_and(|a| named_children(a).iter().all(|n| is_comment(n.kind())));
            for child in &children {
                if !(empty && Some(child.id()) == arguments.map(|a| a.id())) {
                    emit(*child, src, fp);
                }
            }
        }
        _ => children.iter().for_each(|c| emit(*c, src, fp)),
    }
}

/// Modifiers: the annotations first, then `late` (annotations after the type parameters of a method), then the
/// keywords, each in source order.
fn emit_modifiers(node: Node, late: &[&Node], src: &[u8], fp: &mut Fingerprint) {
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    children.iter().filter(|c| is_annotation(c.kind())).for_each(|c| emit(*c, src, fp));
    late.iter().for_each(|a| emit(**a, src, fp));
    children.iter().filter(|c| !is_annotation(c.kind())).for_each(|c| emit(*c, src, fp));
}

/// A declaration with a list of variables. The brackets that all variables share go to the type, as in
/// `int[] a, b` for `int a[], b[]`; the other brackets stay after the name.
fn declarators(node: Node, children: &[Node], src: &[u8], fp: &mut Fingerprint) {
    let vars = children_of_kind(node, "variable_declarator");
    let var_dims = |v: Node| v.child_by_field_name("dimensions").map_or(0, brackets);
    if vars.iter().all(|v| var_dims(*v) == 0) {
        children.iter().for_each(|c| emit(*c, src, fp));
        return;
    }
    let ty = node.child_by_field_name("type");
    let (mut element, mut type_dims) = (ty, 0);
    while let Some(t) = element.filter(|t| t.kind() == "array_type") {
        type_dims += t.child_by_field_name("dimensions").map_or(0, brackets);
        element = t.child_by_field_name("element");
    }
    let common = vars.iter().map(|v| type_dims + var_dims(*v)).min().unwrap_or(0);
    let pairs = |fp: &mut Fingerprint, n: usize| {
        (0..n).for_each(|_| {
            fp.write("[");
            fp.write("]");
        })
    };
    for child in children {
        if Some(child.id()) == ty.map(|t| t.id()) {
            if let Some(e) = element {
                emit(e, src, fp);
            }
            pairs(fp, common);
        } else if child.kind() == "variable_declarator" {
            let dims = child.child_by_field_name("dimensions");
            let mut cursor = child.walk();
            for part in child.children(&mut cursor) {
                if Some(part.id()) == dims.map(|d| d.id()) {
                    continue;
                }
                emit(part, src, fp);
                if child.child_by_field_name("name").is_some_and(|n| n.id() == part.id()) {
                    pairs(fp, type_dims + var_dims(*child) - common);
                }
            }
        } else {
            emit(*child, src, fp);
        }
    }
}

/// The number of `[]` pairs in a `dimensions` node.
fn brackets(dims: Node) -> usize {
    let mut cursor = dims.walk();
    dims.children(&mut cursor).filter(|c| c.kind() == "[").count()
}

fn children_of_kind<'a>(node: Node<'a>, kind: &str) -> Vec<Node<'a>> {
    named_children(node).into_iter().filter(|n| n.kind() == kind).collect()
}

fn is_comment(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment")
}

fn is_annotation(kind: &str) -> bool {
    matches!(kind, "annotation" | "marker_annotation")
}

/// Literals whose text is one token, also when the grammar splits it.
fn is_literal(kind: &str) -> bool {
    matches!(kind, "string_literal" | "character_literal")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    fn parse(src: &str) -> tree_sitter::Tree {
        let mut parser = Parser::new();
        parser.set_language(&tree_sitter_java::LANGUAGE.into()).unwrap();
        parser.parse(src, None).unwrap()
    }

    fn first_type(tree: &tree_sitter::Tree) -> Node<'_> {
        named_children(tree.root_node()).into_iter().find(|n| TYPE_DECLARATIONS.contains(&n.kind())).unwrap()
    }

    fn keys(src: &str) -> Vec<String> {
        let tree = parse(src);
        members(first_type(&tree), src.as_bytes()).into_iter().map(|(k, m)| format!("{k} {}", m.name)).collect()
    }

    fn same_body(a: &str, b: &str) -> bool {
        let (ta, tb) = (parse(a), parse(b));
        body(first_type(&ta), a.as_bytes()) == body(first_type(&tb), b.as_bytes())
    }

    #[test]
    fn member_keys() {
        assert_eq!(
            keys(
                "class A { public A(int a) {} void f(int a, String... b) {} private void g() {} int x, y; \
                  static class In { In() {} } private static class Hid { int h; } }"
            ),
            ["A#<init>(int) <init>:A", "A#f(int,String...) f", "A#x x", "A#y y", "A.In#<init>() <init>:In",]
        );
        assert_eq!(keys("enum E { X, Y; void f() {} }"), ["E#X X", "E#Y Y", "E#f() f"]);
        assert_eq!(keys("record R(int a, long b) {}"), ["R#<init>([int, long]) <init>:R", "R#a() a", "R#b() b"]);
        assert_eq!(keys("@interface N { int v() default 1; }"), ["N#v() v"]);
        assert_eq!(
            keys("class G { void f(java.util.Map<String,java.util.List<int[]>> a, Class<? extends Number> b) {} }"),
            ["G#f(java.util.Map<String, java.util.List<int[]>>,Class<? extends Number>) f"]
        );
    }

    #[test]
    fn body_ignores_how_the_code_is_written() {
        assert!(same_body(
            "class A { int f() { return 1; } }",
            "class A {\n  // c\n  int f() {\n    return 1; /* d */\n  }\n}"
        ));
        assert!(same_body("class A { @D public void f() {} }", "class A { public @D void f() {} }"));
        assert!(same_body("class A { @D public <T> T f() {} }", "class A { public <T> @D T f() {} }"));
        assert!(same_body("class A { @D <T> T f() {} }", "class A { <T> @D T f() {} }"));
        assert!(same_body("class A { int[] f() { return null; } }", "class A { int f()[] { return null; } }"));
        assert!(same_body("class A { int[] a, b; }", "class A { int a[], b[]; }"));
        assert!(same_body("class A { void f() { int[] a = {1}; } }", "class A { void f() { int a[] = {1,}; } }"));
        assert!(same_body("enum E { X, Y }", "enum E { X(), Y, ; }"));
        assert!(same_body("class A { }", "class A { ; }"));
        assert!(!same_body("class A { int a[], b; }", "class A { int[] a, b; }"));
        assert!(!same_body("class A { static public void f() {} }", "class A { public static void f() {} }"));
        assert!(!same_body("class A { int x = (1); }", "class A { int x = 1; }"));
        assert!(!same_body("enum E { X; void f() {} }", "enum E { X; void g() {} }"));
    }

    #[test]
    fn a_trailing_comma_after_comments_is_no_change_and_many_comments_take_linear_time() {
        assert!(same_body("class A { int[] a = {1, 2, /* c */ }; }", "class A { int[] a = {1, 2}; }"));
        assert!(same_body("enum E { X, /* c */ // d\n ; void f() {} }", "enum E { X; void f() {} }"));
        assert!(!same_body("class A { int[] a = {1, /* c */ 2}; }", "class A { int[] a = {1}; }"));
        // A search for the next child from each child was quadratic: 20000 comments took 2 s, 200000 minutes.
        let many = format!("class A {{ int[] a = {{ 1, {}2 }}; }}", "/**/ ".repeat(100_000));
        let start = std::time::Instant::now();
        assert!(same_body(&many, "class A { int[] a = { 1, 2 }; }"));
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }
}
