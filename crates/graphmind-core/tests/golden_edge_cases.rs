use graphmind_core::{parse_single, SymbolKind};

// ══════════════════════════════════════════════════════════════════
// TypeScript edge cases
// ══════════════════════════════════════════════════════════════════

#[test]
fn ts_chained_member_expression() {
    let source = r#"
function doWork() {
    this.a.b.c();
    foo.bar.baz.qux();
}
"#;
    let parsed = parse_single("test.ts", source, "typescript").unwrap();
    for cs in &parsed.call_sites {
        assert!(!cs.callee.contains('.'), "chained member not resolved: '{}'", cs.callee);
    }
    let callees: Vec<&str> = parsed.call_sites.iter().map(|c| c.callee.as_str()).collect();
    assert!(callees.contains(&"c"), "this.a.b.c() should resolve to 'c'");
    assert!(callees.contains(&"qux"), "foo.bar.baz.qux() should resolve to 'qux'");
}

#[test]
fn ts_arrow_function_exported() {
    let source = r#"
export const myHandler = (req: Request) => {
    return process(req);
};
"#;
    let parsed = parse_single("test.ts", source, "typescript").unwrap();
    let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"myHandler"), "exported arrow function missing");
    let sym = parsed.symbols.iter().find(|s| s.name == "myHandler").unwrap();
    assert!(matches!(sym.kind, SymbolKind::Function));
}

#[test]
fn ts_nested_call_in_argument() {
    let source = r#"
function outer() {
    doSomething(getConfig(), helper.run());
}
"#;
    let parsed = parse_single("test.ts", source, "typescript").unwrap();
    let callees: Vec<&str> = parsed.call_sites.iter().map(|c| c.callee.as_str()).collect();
    assert!(callees.contains(&"doSomething"), "missing direct call doSomething");
    assert!(callees.contains(&"getConfig"), "missing nested call getConfig");
    assert!(callees.contains(&"run"), "helper.run() should resolve to 'run'");
}

#[test]
fn ts_constructor_call() {
    let source = r#"
function init() {
    const svc = new MyService();
    const logger = new utils.Logger();
}
"#;
    let parsed = parse_single("test.ts", source, "typescript").unwrap();
    // new expressions are not call_expressions in tree-sitter TS
    // Verify we don't crash or produce garbage
    for cs in &parsed.call_sites {
        assert!(!cs.callee.is_empty(), "empty callee");
    }
}

#[test]
fn ts_empty_file() {
    let parsed = parse_single("empty.ts", "", "typescript").unwrap();
    assert!(parsed.symbols.is_empty());
    assert!(parsed.call_sites.is_empty());
    assert!(parsed.imports.is_empty());
}

#[test]
fn ts_class_with_getters_setters() {
    let source = r#"
class Config {
    get value(): string {
        return this.getValue();
    }
    set value(v: string) {
        this.setValue(v);
    }
    private getValue(): string { return ""; }
    private setValue(v: string) {}
}
"#;
    let parsed = parse_single("test.ts", source, "typescript").unwrap();
    let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"Config"), "missing class Config");
    assert!(names.contains(&"getValue"), "missing method getValue");
    assert!(names.contains(&"setValue"), "missing method setValue");
}

#[test]
fn ts_multiple_imports() {
    let source = r#"
import { foo, bar } from './module1';
import DefaultExport from './module2';
import * as utils from './utils';
"#;
    let parsed = parse_single("test.ts", source, "typescript").unwrap();
    assert_eq!(parsed.imports.len(), 3, "should have 3 import statements");

    let all_specs: Vec<&str> = parsed.imports.iter()
        .flat_map(|i| i.specifiers.iter().map(|s| s.as_str()))
        .collect();
    assert!(all_specs.contains(&"foo"), "missing specifier foo");
    assert!(all_specs.contains(&"bar"), "missing specifier bar");
    assert!(all_specs.contains(&"DefaultExport"), "missing default export");
}

/// Functions held by a const or an object key are symbols, and own the calls made
/// inside them at top level. Inside another function, the calls stay with it.
const ASSIGNED_FUNCTIONS: &str = r#"
export const arrow = () => helperA();
const arrowBlock = () => { helperB(); };
const assignedFn = function () { helperC(); };
const assignedGen = function* () { yield helperD(); };
const obj = {
  fe: function () { helperE(); },
  gen: function* () { yield helperF(); },
  ar: () => helperG(),
  m() { helperH(); },
};
function outer(items) {
  items.map((x) => helperI(x));
  const local = () => helperJ();
  var untracked = () => helperK();
}
function handler() { helperL(); }
function registers() { register({ handler: () => helperM() }); }
function A() { const onClick = () => api.saveA(); }
function B() { const onClick = () => api.saveB(); }
function setup(app) { const route = (req) => db.query(req); app.get("/", route); }
const Component = () => { const inner = () => helperN(); return inner; };
describe("a", () => { const setupA = () => mountA(); const shared = () => mountC(); });
describe("b", () => { const shared = () => mountD(); });
"#;

fn parse_js_and_ts(source: &str) -> Vec<(&'static str, graphmind_core::ParsedFile)> {
    [("typescript", "test.ts"), ("javascript", "test.js")]
        .into_iter()
        .map(|(lang, path)| (lang, parse_single(path, source, lang).unwrap()))
        .collect()
}

fn callers<'a>(parsed: &'a graphmind_core::ParsedFile, callee: &str) -> Vec<&'a str> {
    parsed
        .call_sites
        .iter()
        .filter(|c| c.callee == callee)
        .map(|c| c.caller.as_str())
        .collect()
}

#[test]
fn ts_assigned_functions_are_symbols() {
    for (lang, parsed) in parse_js_and_ts(ASSIGNED_FUNCTIONS) {
        let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
        for expected in [
            "arrow", "arrowBlock", "assignedFn", "assignedGen",
            "obj.fe", "obj.gen", "obj.ar", "obj.m", "outer", "local", "Component", "inner",
        ] {
            assert!(names.contains(&expected), "{lang}: {expected} missing from {names:?}");
        }
    }
}

#[test]
fn ts_each_call_has_exactly_its_owner_as_caller() {
    for (lang, parsed) in parse_js_and_ts(ASSIGNED_FUNCTIONS) {
        for (callee, expected) in [
            ("helperA", "arrow"),
            ("helperB", "arrowBlock"),
            ("helperC", "assignedFn"),
            ("helperD", "assignedGen"),
            ("helperE", "obj.fe"),
            ("helperF", "obj.gen"),
            ("helperG", "obj.ar"),
            ("helperH", "obj.m"),
            // Inside a function, callbacks and locals leave their calls to it.
            ("helperI", "outer"),
            ("helperJ", "outer"),
            ("helperK", "outer"),
            ("helperL", "handler"),
            // An object key named like another symbol does not take the call.
            ("helperM", "registers"),
            // Same-named locals of two functions are not mixed up.
            ("saveA", "A"),
            ("saveB", "B"),
            // A callback passed around keeps its function in blast radius.
            ("query", "setup"),
            ("helperN", "Component"),
        ] {
            assert_eq!(callers(&parsed, callee), [expected], "{lang}: callers of {callee}");
        }
        // Locals of blocks outside any function (Jest `describe`) have no owner, so
        // same-named ones in sibling blocks cannot be confused.
        for callee in ["mountA", "mountC", "mountD"] {
            assert!(callers(&parsed, callee).is_empty(), "{lang}: callers of {callee}");
        }
    }
}

// ══════════════════════════════════════════════════════════════════
// Python edge cases
// ══════════════════════════════════════════════════════════════════

#[test]
fn python_nested_calls() {
    let source = r#"
def process():
    result = transform(data.get("key"))
    db.session.commit()
"#;
    let parsed = parse_single("test.py", source, "python").unwrap();
    let callees: Vec<&str> = parsed.call_sites.iter().map(|c| c.callee.as_str()).collect();
    assert!(callees.contains(&"transform"), "missing transform");
    assert!(callees.contains(&"get"), "data.get() should resolve to 'get'");
    assert!(callees.contains(&"commit"), "db.session.commit() should resolve to 'commit'");
}

#[test]
fn python_decorator_not_a_symbol() {
    let source = r#"
def my_decorator(func):
    def wrapper(*args):
        return func(*args)
    return wrapper

@my_decorator
def decorated_fn():
    pass
"#;
    let parsed = parse_single("test.py", source, "python").unwrap();
    let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"my_decorator"));
    assert!(names.contains(&"decorated_fn"));
}

#[test]
fn python_docstring_extracted() {
    let source = r#"
class MyService:
    """A service that does things."""

    def my_method(self):
        """Do the thing."""
        pass
"#;
    let parsed = parse_single("test.py", source, "python").unwrap();
    let cls = parsed.symbols.iter().find(|s| s.name == "MyService").unwrap();
    assert!(cls.doc.is_some(), "class docstring should be extracted");
}

// ══════════════════════════════════════════════════════════════════
// Go edge cases
// ══════════════════════════════════════════════════════════════════

#[test]
fn go_interface_detected() {
    let source = r#"
package main

type Repository interface {
    FindByID(id string) (*Entity, error)
    Save(entity *Entity) error
}
"#;
    let parsed = parse_single("test.go", source, "go").unwrap();
    let repo = parsed.symbols.iter().find(|s| s.name == "Repository").unwrap();
    assert!(matches!(repo.kind, SymbolKind::Interface));
}

#[test]
fn go_multiple_returns() {
    let source = r#"
package main

func divide(a, b float64) (float64, error) {
    if b == 0 {
        return 0, fmt.Errorf("division by zero")
    }
    return a / b, nil
}
"#;
    let parsed = parse_single("test.go", source, "go").unwrap();
    let func = parsed.symbols.iter().find(|s| s.name == "divide").unwrap();
    assert!(func.signature.is_some());
}

// ══════════════════════════════════════════════════════════════════
// Rust edge cases
// ══════════════════════════════════════════════════════════════════

#[test]
fn rust_scoped_call_resolved() {
    let source = r#"
fn process() {
    let result = String::from("hello");
    let v = Vec::new();
    self.logger.info("test");
}
"#;
    let parsed = parse_single("test.rs", source, "rust").unwrap();
    let callees: Vec<&str> = parsed.call_sites.iter().map(|c| c.callee.as_str()).collect();
    assert!(callees.contains(&"from"), "String::from should resolve to 'from'");
    assert!(callees.contains(&"new"), "Vec::new should resolve to 'new'");
    assert!(callees.contains(&"info"), "self.logger.info should resolve to 'info'");
    for cs in &parsed.call_sites {
        assert!(!cs.callee.contains("::"), "scoped identifier not resolved: '{}'", cs.callee);
        assert!(!cs.callee.contains('.'), "field expression not resolved: '{}'", cs.callee);
    }
}

#[test]
fn rust_trait_and_impl() {
    let source = r#"
pub trait Handler {
    fn handle(&self, req: Request) -> Response;
}

pub struct MyHandler;

impl Handler for MyHandler {
    fn handle(&self, req: Request) -> Response {
        self.process(req)
    }
}

impl MyHandler {
    fn process(&self, req: Request) -> Response {
        Response::ok()
    }
}
"#;
    let parsed = parse_single("test.rs", source, "rust").unwrap();
    let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"Handler"), "missing trait Handler");
    assert!(names.contains(&"MyHandler"), "missing struct MyHandler");
    assert!(names.contains(&"handle"), "missing impl method handle");
    assert!(names.contains(&"process"), "missing impl method process");

    let trait_sym = parsed.symbols.iter().find(|s| s.name == "Handler").unwrap();
    assert!(matches!(trait_sym.kind, SymbolKind::Interface));

    let methods: Vec<_> = parsed.symbols.iter().filter(|s| matches!(s.kind, SymbolKind::Method)).collect();
    assert!(methods.len() >= 2, "should have at least 2 methods (handle, process)");
}

#[test]
fn rust_constants_statics_and_variants_are_symbols() {
    let source = r#"
/// Most names per fact.
pub const MAX_ANCHORS: usize = 5;
static GREETING: &str = "hi";

pub enum Skip {
    NotASymbol,
    Ambiguous(usize),
    Failed { reason: String },
}

impl Skip {
    const DEFAULT: Skip = Skip::NotASymbol;
}
"#;
    let parsed = parse_single("test.rs", source, "rust").unwrap();
    let sym = |name: &str| parsed.symbols.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name}"));
    for name in ["MAX_ANCHORS", "GREETING", "DEFAULT"] {
        assert_eq!(sym(name).kind, SymbolKind::Constant, "{name}");
    }
    for name in ["NotASymbol", "Ambiguous", "Failed"] {
        assert_eq!(sym(name).kind, SymbolKind::Variant, "{name}");
    }
    let doc = sym("MAX_ANCHORS").doc.clone();
    assert!(doc.as_deref().is_some_and(|d| d.contains("Most names per fact.")), "{doc:?}");
    assert_eq!((sym("Failed").line_start, sym("Failed").line_end), (9, 9));
}

#[test]
fn ruby_constants_are_symbols() {
    let source = r#"
class Customer < ApplicationRecord
  # Partner tag.
  TAG_TILVEST = 'tilvest'.freeze
  STATUSES = %w[
    active
    closed
  ].freeze
  Point = Struct.new(:x, :y)

  def tag
    local = TAG_TILVEST
    @tag ||= local
  end
end
"#;
    let parsed = parse_single("customer.rb", source, "ruby").unwrap();
    let sym = |name: &str| parsed.symbols.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name}"));
    for name in ["TAG_TILVEST", "STATUSES", "Point"] {
        assert_eq!(sym(name).kind, SymbolKind::Constant, "{name}");
    }
    assert_eq!((sym("STATUSES").line_start, sym("STATUSES").line_end), (5, 8));
    let doc = sym("TAG_TILVEST").doc.clone();
    assert!(doc.as_deref().is_some_and(|d| d.contains("Partner tag.")), "{doc:?}");
    let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(!names.contains(&"local") && !names.contains(&"@tag"), "{names:?}");
}

#[test]
fn ruby_comment_above_the_first_statement_of_a_class_is_its_doc() {
    let source = r#"
class Customer
  # Display name.
  def name; end
end

class Wallet # rubocop:disable Metrics/ClassLength
  def address; end
end
"#;
    let parsed = parse_single("models.rb", source, "ruby").unwrap();
    let doc = |name: &str| parsed.symbols.iter().find(|s| s.name == name).unwrap().doc.clone();
    assert_eq!(doc("name").as_deref(), Some("# Display name."));
    assert_eq!(doc("address"), None);
}

// ══════════════════════════════════════════════════════════════════
// FTS query conversion (unit-level)
// ══════════════════════════════════════════════════════════════════

#[test]
fn fts_query_conversion_logic() {
    // Simulates the MCP handler's query conversion
    let convert = |raw: &str| -> String {
        raw.split(';')
            .flat_map(|part| part.split_whitespace())
            .filter(|w| w.len() > 1)
            .map(|w| format!("{w}*"))
            .collect::<Vec<_>>()
            .join(" OR ")
    };

    assert_eq!(convert("createWallet"), "createWallet*");
    assert_eq!(convert("create wallet"), "create* OR wallet*");
    assert_eq!(convert("auth; validate token"), "auth* OR validate* OR token*");
    assert_eq!(convert("a b"), "", "single-char words filtered out");
    assert_eq!(convert("handleCreate; getBalance"), "handleCreate* OR getBalance*");
}

// ══════════════════════════════════════════════════════════════════
// Unsupported language
// ══════════════════════════════════════════════════════════════════

#[test]
fn unsupported_language_returns_error() {
    let result = parse_single("test.xyz", "some content", "cobol");
    assert!(result.is_err());
}
