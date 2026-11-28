# rhai-scraper

**rhai-scraper** is a CSS-selector HTML parsing package for the [Rhai](https://rhai.rs) scripting language, plus a rhai-free Rust core that host code can reuse. Scripts hand in an HTML string and a CSS selector and get back one object map per matching element, jsoup-style.

- Backed by [scraper](https://crates.io/crates/scraper) (html5ever): tags, classes, IDs, descendant/child combinators, attribute selectors, pseudo-classes.
- Pure computation: no I/O, no global state, safe on any thread.
- The same query engine runs without Rhai, for background threads in the host.

```toml
[dependencies]
rhai-scraper = "0.1"
```

The full documentation below is in Chinese.

---

## 脚本 API

拿到 HTML 的脚本（用 [`rhai-httpx`](https://crates.io/crates/rhai-httpx) 抓的，或者插件宿主递过来的）自己没法查询它。`rhai-scraper` 给脚本一套 jsoup 风格的 API：

| 函数 | 返回 |
| --- | --- |
| `html_select(html, css)` | 每个匹配一个 map：`#{ tag, text, inner_html, outer_html, attrs }` |
| `html_select_text(html, css)` | `[text, …]`，只取每个匹配元素的文本 |
| `html_select_attr(html, css, attr)` | 每个匹配元素上 `attr` 的值；没有这个属性的元素跳过 |

```rhai
let resp = http_get("https://example.com/bbs");
let links = html_select(resp.body, "[href^=\"/bbs/cposts/\"]");
for link in links {
    print(`${link.text} -> ${link.attrs.href}`);
}

// 便捷形式
let titles = html_select_text(resp.body, "h2.title");
let urls = html_select_attr(resp.body, "a.item", "href");
```

`attrs` 是属性名到值的 map（Rhai 的 map 无序；纯 Rust 核心保持文档顺序）。`text` 是元素内文本原样拼接，空白归一化由调用方自己做。

选择器解析失败抛 Rhai 运行时错误，消息带 `scraper:` 前缀（和 `rhai-httpx` 的 `httpx:` 是同一约定）。一个都没匹配到是正常的空数组，不是错误。

## 宿主侧用法

```rust
use rhai::Engine;
use rhai::packages::Package;
use rhai_scraper::ScraperPackage;

let mut engine = Engine::new();
ScraperPackage.register_into_engine(&mut engine);
```

同一套查询引擎不经过 Rhai 也能用：

```rust
use rhai_scraper::select;

let sels = select(html_body, r#"[href^="/bbs/cposts/"]"#)?;
for s in sels {
    println!("{} ({})", s.text, s.attr("href").unwrap_or("-"));
}
```

## 线程

纯计算，没有 I/O，也没有全局状态。任何线程上都能用，也允许引擎做常量折叠。每次调用都会重新解析 HTML（html5ever 的文档不能 `Clone`），大文档建议在后台线程走纯 Rust 的 `select`。

## 安全说明

- 纯计算，没有 I/O：选择器只作用于传进来的文本，这个 crate 开不了 socket 和文件，也起不了进程。
- 解析很大或恶意的 HTML，CPU 和内存开销与体积成正比，这部分算在调用方的时间片里，所以要限制交给脚本的 HTML 大小（比如用 `rhai-httpx` 的响应体上限）。

## 许可

MIT OR Apache-2.0。
