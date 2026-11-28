//! CSS-selector HTML parsing package for the [rhai](https://rhai.rs) scripting
//! language.
//!
//! [`ScraperPackage`] registers a jsoup-style query API into a rhai
//! [`Engine`](rhai::Engine): scripts hand in an HTML string and a CSS
//! selector, and get back one object map per matching element (tag, text,
//! inner/outer HTML, attributes). It is backed by [`scraper`]
//! (html5ever), so selectors are the familiar browser-grade subset — types,
//! classes, IDs, descendant/child combinators, attribute selectors and
//! pseudo-classes.
//!
//! The same query engine is available as **plain Rust** — [`select`] takes
//! `(&str, &str)` and returns [`Vec<Selection>`] with no rhai types involved,
//! so hosts can reuse it for background-thread work (task runners, workers)
//! while scripts get the package API.
//!
//! # Example
//!
//! ```
//! use rhai::Engine;
//! use rhai::packages::Package;
//! use rhai_scraper::ScraperPackage;
//!
//! let mut engine = Engine::new();
//! ScraperPackage.register_into_engine(&mut engine);
//!
//! let count: i64 = engine
//!     .eval(
//!         r#"
//!         let items = html_select("<ul><li class='x'>a</li><li>b</li></ul>", "li");
//!         items.len()
//!     "#,
//!     )
//!     .unwrap();
//! assert_eq!(count, 2);
//! ```
//!
//! # Script API
//!
//! * `html_select(html, css)` — one map per match:
//!   `#{ tag, text, inner_html, outer_html, attrs }`, where `attrs` is a
//!   `map` of attribute name → value.
//! * `html_select_text(html, css)` — just `[text, …]`, one entry per match.
//! * `html_select_attr(html, css, attr)` — the value of `attr` on each
//!   matching element; elements that lack the attribute are skipped.
//!
//! Selector parse failures raise a rhai runtime error whose message starts
//! with `scraper:` (same convention as `rhai-httpx`'s `httpx:`). An empty
//! match set is **not** an error — you get an empty array.
//!
//! # Threading / safety
//!
//! Pure computation, no I/O and no global state: the selector only ever acts
//! on the HTML text passed in, so it is safe on any thread and allowed to be
//! constant-folded by the engine. The cost of parsing a large HTML string
//! falls inside the caller's time slice — for big documents, prefer the
//! plain-Rust [`select`] on a background thread.

use std::fmt;

use rhai::packages::Package;
use rhai::{Dynamic, EvalAltResult, FuncRegistration, Map, Module, Position};
use scraper::{ElementRef, Html, Selector};

// ---------------------------------------------------------------------------
// Plain-Rust core (no rhai types) — usable from hosts / background threads.
// ---------------------------------------------------------------------------

/// One element matched by a CSS selector (plain Rust, rhai-free).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// Element tag name, lowercased by the HTML parser (e.g. `"div"`).
    pub tag: String,
    /// All text inside the element, concatenated in document order,
    /// verbatim (whitespace is *not* normalized — collapse it yourself).
    pub text: String,
    /// The element's inner HTML (children only).
    pub inner_html: String,
    /// The element's outer HTML (including the element itself).
    pub outer_html: String,
    /// Attributes in document order.
    pub attrs: Vec<(String, String)>,
}

impl Selection {
    /// Value of the named attribute, if present.
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Failure of a query (plain Rust, POD — no borrowed lifetimes, no source
/// error object).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScraperError {
    /// The CSS selector that failed to parse.
    pub selector: String,
    /// Why it failed, as reported by the selector parser.
    pub reason: String,
}

impl fmt::Display for ScraperError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "scraper: invalid selector {:?}: {}",
            self.selector, self.reason
        )
    }
}

impl std::error::Error for ScraperError {}

/// Select elements from `html` with the CSS selector `css` (plain Rust,
/// rhai-free).
///
/// The `html` string is parsed from scratch on every call — there is no
/// reusable document handle ([`Html`](scraper::Html) is not `Clone`), so
/// keep hot loops in mind and consider caching results at the call site.
///
/// # Errors
///
/// Returns [`ScraperError`] if `css` is not a valid selector. An empty
/// match set is a normal `Ok(vec![])`.
///
/// # Example
///
/// ```
/// use rhai_scraper::select;
///
/// let sels = select("<ul><li>a</li><li>b</li></ul>", "li").unwrap();
/// assert_eq!(sels.len(), 2);
/// assert_eq!(sels[0].tag, "li");
/// assert_eq!(sels[0].text, "a");
/// ```
pub fn select(html: &str, css: &str) -> Result<Vec<Selection>, ScraperError> {
    let selector = Selector::parse(css).map_err(|e| ScraperError {
        selector: css.to_string(),
        reason: e.to_string(),
    })?;
    let doc = Html::parse_document(html);
    Ok(doc.select(&selector).map(selection_from).collect())
}

/// Extract the [`Selection`] fields from one [`ElementRef`].
fn selection_from(el: ElementRef<'_>) -> Selection {
    Selection {
        tag: el.value().name().to_string(),
        text: el.text().collect(),
        inner_html: el.inner_html(),
        outer_html: el.html(),
        // `Element::attrs` is an `IndexMap` (with the `deterministic`
        // feature) — document order is preserved.
        attrs: el
            .value()
            .attrs
            .iter()
            .map(|(k, v)| (k.local.as_ref().to_string(), v.as_ref().to_string()))
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// rhai package adapter.
// ---------------------------------------------------------------------------

/// Wrap a plain [`ScraperError`] as a rhai runtime error (`scraper:` prefix).
fn scraper_err(e: ScraperError) -> Box<EvalAltResult> {
    Box::new(EvalAltResult::ErrorRuntime(
        e.to_string().into(),
        Position::NONE,
    ))
}

/// Convert a [`Selection`] into the script-facing object map.
fn selection_to_map(sel: &Selection) -> Map {
    let mut attrs = Map::new();
    for (k, v) in &sel.attrs {
        attrs.insert(k.as_str().into(), Dynamic::from(v.clone()));
    }

    let mut out = Map::new();
    out.insert("tag".into(), Dynamic::from(sel.tag.clone()));
    out.insert("text".into(), Dynamic::from(sel.text.clone()));
    out.insert("inner_html".into(), Dynamic::from(sel.inner_html.clone()));
    out.insert("outer_html".into(), Dynamic::from(sel.outer_html.clone()));
    out.insert("attrs".into(), attrs.into());
    out
}

/// rhai [`Package`] exposing the CSS-selector HTML query API.
///
/// Stateless — clone and register freely; every
/// [`Engine`](rhai::Engine) sees the same pure functions.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScraperPackage;

impl Package for ScraperPackage {
    fn init(m: &mut Module) {
        register_scraper_fns(m);
    }

    fn as_shared_module(&self) -> rhai::Shared<Module> {
        let mut m = Module::new();
        Self::init(&mut m);
        m.into()
    }
}

/// Register all script functions into `module` (stateless — nothing to
/// capture).
fn register_scraper_fns(m: &mut Module) {
    // All three functions are pure (no I/O, no global state), so the
    // default purity/volatility applies and the engine may
    // constant-fold calls with literal arguments.

    // html_select(html, css) -> [#{ tag, text, inner_html, outer_html, attrs }, …]
    FuncRegistration::new("html_select")
        .in_global_namespace()
        .set_into_module(m, |html: &str, css: &str| {
            select(html, css)
                .map(|sels| {
                    sels.iter()
                        .map(selection_to_map)
                        .map(Dynamic::from)
                        .collect::<Vec<_>>()
                })
                .map_err(scraper_err)
        });

    // html_select_text(html, css) -> [text, …]
    FuncRegistration::new("html_select_text")
        .in_global_namespace()
        .set_into_module(m, |html: &str, css: &str| {
            select(html, css)
                .map(|sels| {
                    sels.iter()
                        .map(|s| Dynamic::from(s.text.clone()))
                        .collect::<Vec<_>>()
                })
                .map_err(scraper_err)
        });

    // html_select_attr(html, css, attr) -> [value, …]; elements without
    // the attribute are skipped.
    FuncRegistration::new("html_select_attr")
        .in_global_namespace()
        .set_into_module(m, |html: &str, css: &str, attr: &str| {
            select(html, css)
                .map(|sels| {
                    sels.iter()
                        .filter_map(|s| s.attr(attr).map(str::to_string))
                        .map(Dynamic::from)
                        .collect::<Vec<_>>()
                })
                .map_err(scraper_err)
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhai::Engine;
    use rhai::packages::Package;

    const DOC: &str = r#"<html><body>
        <div id="main" class="container" data-role="root">
            <h1>Title</h1>
            <a href="/top" title="go">Top</a>
            <a href="/bbs/cposts/1">Post 1</a>
            <a href="/bbs/cposts/2">Post 2</a>
            <p class="item">first <b>bold</b> piece</p>
            <p class="item">second</p>
        </div>
    </body></html>"#;

    #[test]
    fn tag_selector() {
        let sels = select(DOC, "h1").unwrap();
        assert_eq!(sels.len(), 1);
        assert_eq!(sels[0].tag, "h1");
        assert_eq!(sels[0].text, "Title");
    }

    #[test]
    fn id_and_class_selectors() {
        let by_id = select(DOC, "#main").unwrap();
        assert_eq!(by_id.len(), 1);
        assert_eq!(by_id[0].tag, "div");

        let by_class = select(DOC, ".item").unwrap();
        assert_eq!(by_class.len(), 2);
        assert_eq!(by_class[0].tag, "p");
        assert_eq!(by_class[0].text, "first bold piece");
    }

    #[test]
    fn descendant_selector() {
        // "#main > p" would also work; check descendant matching across
        // nesting levels too.
        let sels = select(DOC, "#main a").unwrap();
        assert_eq!(sels.len(), 3);
        assert_eq!(sels[0].tag, "a");
        assert_eq!(sels[0].attr("href"), Some("/top"));
    }

    #[test]
    fn attribute_selector_prefix_match() {
        let sels = select(DOC, r#"[href^="/bbs/cposts/"]"#).unwrap();
        assert_eq!(sels.len(), 2);
        assert_eq!(sels[0].text, "Post 1");
        assert_eq!(sels[1].text, "Post 2");
    }

    #[test]
    fn multiple_matches_keep_document_order() {
        let sels = select(DOC, "a").unwrap();
        let hrefs: Vec<_> = sels.iter().filter_map(|s| s.attr("href")).collect();
        assert_eq!(hrefs, ["/top", "/bbs/cposts/1", "/bbs/cposts/2"]);
    }

    #[test]
    fn attrs_kept_in_document_order() {
        let sels = select(DOC, "#main").unwrap();
        let names: Vec<_> = sels[0].attrs.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["id", "class", "data-role"]);
    }

    #[test]
    fn text_is_verbatim_concatenation() {
        // Nested inline markup is flattened; surrounding whitespace/newlines
        // from the source are kept — normalization is the caller's job.
        let sels = select(DOC, "p.item").unwrap();
        assert_eq!(sels[0].text, "first bold piece");
        // inner/outer HTML keep the markup.
        assert_eq!(sels[0].inner_html, "first <b>bold</b> piece");
        assert!(sels[0].outer_html.starts_with("<p class=\"item\">"));
        assert!(sels[0].outer_html.ends_with("</p>"));
    }

    #[test]
    fn invalid_css_is_an_error_with_reason() {
        let err = select(DOC, "a[href^=").unwrap_err();
        assert_eq!(err.selector, "a[href^=");
        assert!(!err.reason.is_empty());
        assert!(err.to_string().starts_with("scraper:"));
        assert!(err.to_string().contains("a[href^="));
    }

    #[test]
    fn plain_text_input_yields_empty() {
        assert!(
            select("just some plain text, no markup", "div")
                .unwrap()
                .is_empty()
        );
        assert!(select("", "div").unwrap().is_empty());
    }

    // -- rhai package layer --------------------------------------------------

    fn engine() -> Engine {
        let mut engine = Engine::new();
        ScraperPackage.register_into_engine(&mut engine);
        engine
    }

    #[test]
    fn rhai_html_select_returns_object_maps() {
        let result: rhai::Array = engine()
            .eval(
                r##"
                let items = html_select("<div id='m'><a href='/x'>link</a></div>", "#m a");
                let it = items[0];
                // Script-side sanity check on the map fields (fails loudly if
                // any is missing / mistyped).
                if it.tag != "a" || it.text != "link" || it.inner_html != "link"
                    || it.attrs.href != "/x" {
                    throw "bad map fields";
                }
                items
            "##,
            )
            .unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn rhai_html_select_text_is_flat_strings() {
        let texts: rhai::Array = engine()
            .eval(
                r#"
                html_select_text("<ul><li>a</li><li>b</li></ul>", "li")
            "#,
            )
            .unwrap();
        let texts: Vec<String> = texts
            .into_iter()
            .map(|d| d.into_string().unwrap())
            .collect();
        assert_eq!(texts, ["a", "b"]);
    }

    #[test]
    fn rhai_html_select_attr_skips_missing() {
        let vals: rhai::Array = engine()
            .eval(
                r#"
                html_select_attr("<a href='/1'>x</a><a>nolink</a><a href='/2'>y</a>", "a", "href")
            "#,
            )
            .unwrap();
        let vals: Vec<String> = vals.into_iter().map(|d| d.into_string().unwrap()).collect();
        assert_eq!(vals, ["/1", "/2"]);
    }

    #[test]
    fn rhai_invalid_selector_raises_scraper_prefixed_error() {
        let err = engine()
            .eval::<rhai::Array>("html_select(\"<div/>\", \"div[\")")
            .unwrap_err();
        assert!(err.to_string().contains("scraper:"), "{err}");
    }

    #[test]
    fn rhai_empty_match_is_empty_array_not_error() {
        let empty: rhai::Array = engine()
            .eval("html_select(\"plain text\", \"table\")")
            .unwrap();
        assert!(empty.is_empty());
    }
}
