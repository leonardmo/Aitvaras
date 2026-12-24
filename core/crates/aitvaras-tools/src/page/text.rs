//! A page's text for an agent: plain text with Markdown's headings, lists,
//! links and code. Built from the tokens alone, without a tree, so a page's
//! nesting costs nothing and can't overflow the stack.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use html5ever::TokenizerResult;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use url::Url;

/// The tokenizer compares a tag's attributes with each other, so a tag with
/// very many takes very long. After this the page ends where it is.
const LONGEST: Duration = Duration::from_secs(5);
/// How much is parsed between two looks at the clock, in bytes.
const STEP: usize = 4096;
/// Less text than this in `<main>` isn't the page's content.
const SHORTEST_MAIN: usize = 200;
/// The page ends where its text gets longer than this, in bytes.
const MAX_TEXT: usize = 5 * 1024 * 1024;
/// A link longer than this is left out, in bytes: written out in full, a
/// short one in the page can become an address of any length.
const MAX_LINK: usize = 2_000;

pub(crate) struct Text {
    pub(crate) title: String,
    pub(crate) text: String,
    /// Not all of it was parsed.
    pub(crate) cut: bool,
}

/// `body` as text: by the site's charset, else the page's own, else UTF-8.
pub(crate) fn decode(body: &[u8], charset: Option<&str>) -> String {
    let named = || {
        let start = String::from_utf8_lossy(&body[..body.len().min(1024)]).to_ascii_lowercase();
        let (_, name) = start.split_once("charset=")?;
        let name: String = name
            .trim_start_matches(['"', '\''])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "-_:".contains(*c))
            .collect();
        encoding_rs::Encoding::for_label(name.as_bytes())
    };
    let encoding = charset
        .and_then(|name| encoding_rs::Encoding::for_label(name.as_bytes()))
        .or_else(named)
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(body).0.into_owned()
}

pub(crate) fn from_html(html: &str, base: &Url) -> Text {
    let writer = Writer {
        page: RefCell::new(Page {
            base: base.clone(),
            ..Page::default()
        }),
    };
    let tokenizer = Tokenizer::new(writer, TokenizerOpts::default());
    let input = BufferQueue::default();
    let started = Instant::now();
    let mut rest = html;
    let mut cut = false;
    while !rest.is_empty() {
        if started.elapsed() > LONGEST || tokenizer.sink.page.borrow().out.len() > MAX_TEXT {
            cut = true;
            break;
        }
        let (step, after) = rest.split_at(rest.floor_char_boundary(STEP));
        input.push_back(StrTendril::from_slice(step));
        while !matches!(tokenizer.feed(&input), TokenizerResult::Done) {}
        rest = after;
    }
    if !cut {
        tokenizer.end();
    }
    let mut page = tokenizer.sink.page.take();
    page.end_link();
    let main = page
        .main
        .and_then(|(from, to)| page.out.get(from..to.unwrap_or(page.out.len())))
        .map(str::trim)
        .filter(|main| main.len() >= SHORTEST_MAIN);
    Text {
        title: page.title.split_whitespace().collect::<Vec<_>>().join(" "),
        text: main.unwrap_or_else(|| page.out.trim()).to_owned(),
        cut,
    }
}

struct Writer {
    page: RefCell<Page>,
}

struct Page {
    base: Url,
    title: String,
    in_title: bool,
    out: String,
    /// Line breaks before the next text.
    breaks: usize,
    /// A space before the next text.
    space: bool,
    /// Before the next text: `# `, `- `.
    mark: &'static str,
    /// Inside `<pre>`.
    pre: usize,
    /// The element whose content is left out, and how deep in it we are.
    skip: Option<(String, usize)>,
    /// The open link, and whether its `[` is written.
    link: Option<(String, bool)>,
    /// Where the first `<main>` is in `out`.
    main: Option<(usize, Option<usize>)>,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            #[allow(clippy::unwrap_used)] // A constant.
            base: Url::parse("https://example.invalid").unwrap(),
            title: String::new(),
            in_title: false,
            out: String::new(),
            breaks: 0,
            space: false,
            mark: "",
            pre: 0,
            skip: None,
            link: None,
            main: None,
        }
    }
}

impl TokenSink for Writer {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut page = self.page.borrow_mut();
        match token {
            Token::CharacterTokens(text) => page.text(&text),
            Token::TagToken(tag) => return page.tag(&tag),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

impl Page {
    fn text(&mut self, text: &str) {
        if self.in_title {
            self.title.push_str(text);
            return;
        }
        if self.skip.is_some() {
            return;
        }
        if self.pre > 0 {
            self.before();
            self.out.push_str(text);
            return;
        }
        for (at, word) in text.split(char::is_whitespace).enumerate() {
            self.space |= at > 0;
            if !word.is_empty() {
                self.before();
                self.out.push_str(word);
            }
        }
    }

    /// Writes what is due before the next text.
    fn before(&mut self) {
        if self.breaks > 0 {
            self.out.truncate(self.out.trim_end_matches(' ').len());
            if !self.out.is_empty() {
                self.out.extend(std::iter::repeat_n('\n', self.breaks));
            }
        } else if self.space && !self.out.is_empty() {
            self.out.push(' ');
        }
        (self.breaks, self.space) = (0, false);
        self.out.push_str(std::mem::take(&mut self.mark));
        if let Some((_, written)) = &mut self.link
            && !std::mem::replace(written, true)
        {
            self.out.push('[');
        }
    }

    fn lines(&mut self, breaks: usize) {
        self.breaks = self.breaks.max(breaks);
        self.space = false;
    }

    fn end_link(&mut self) {
        if let Some((to, true)) = self.link.take() {
            self.out.push_str("](");
            self.out.push_str(&to);
            self.out.push(')');
        }
    }

    fn tag(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name: &str = &tag.name;
        let start = tag.kind == TagKind::StartTag;
        if let Some((skipped, depth)) = &mut self.skip {
            if skipped == name {
                if !start {
                    *depth -= 1;
                } else if !tag.self_closing {
                    *depth += 1;
                }
                if *depth == 0 {
                    self.skip = None;
                }
            }
            // Its text still has to be read as the browser would.
            return if start {
                raw(name)
            } else {
                TokenSinkResult::Continue
            };
        }
        if start && left_out(tag) {
            self.skip = Some((name.to_owned(), 1));
            return raw(name);
        }
        match name {
            // Only the page's own: pictures have titles too.
            "title" => {
                self.in_title = start && self.title.is_empty();
                if start && !self.in_title {
                    self.skip = Some((name.to_owned(), 1));
                }
                return if start {
                    raw(name)
                } else {
                    TokenSinkResult::Continue
                };
            }
            "main" => {
                self.lines(2);
                // The next text drops them, which would move the start.
                self.out.truncate(self.out.trim_end_matches(' ').len());
                if start && self.main.is_none() {
                    self.main = Some((self.out.len(), None));
                } else if !start && let Some((_, end @ None)) = &mut self.main {
                    *end = Some(self.out.len());
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.lines(2);
                self.mark = match (start, name) {
                    (false, _) => "",
                    (true, "h1") => "# ",
                    (true, "h2") => "## ",
                    (true, "h3") => "### ",
                    (true, _) => "#### ",
                };
            }
            "li" => {
                self.lines(1);
                self.mark = if start { "- " } else { "" };
            }
            "pre" => {
                if start {
                    self.lines(2);
                    if self.pre == 0 {
                        self.before();
                        self.out.push_str("```\n");
                    }
                    self.pre += 1;
                } else if self.pre > 0 {
                    self.pre -= 1;
                    if self.pre == 0 {
                        self.end_link();
                        self.out.push_str("\n```");
                        self.lines(2);
                    }
                }
            }
            "br" => {
                if self.pre > 0 {
                    self.out.push('\n');
                } else {
                    self.lines(1);
                }
            }
            "tr" | "dt" | "dd" | "option" => self.lines(1),
            "td" | "th" => {
                if !start && self.pre == 0 {
                    self.out.push_str(" |");
                    self.space = true;
                }
            }
            "a" => {
                self.end_link();
                if start && let Some(to) = self.address(tag) {
                    self.link = Some((to, false));
                }
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "nav" | "aside" | "ul"
            | "ol" | "dl" | "table" | "blockquote" | "figure" | "figcaption" | "form" | "hr"
            | "details" | "summary" | "fieldset" | "address" => {
                self.lines(if matches!(name, "div" | "header" | "footer") {
                    1
                } else {
                    2
                });
            }
            _ => {}
        }
        if start {
            raw(name)
        } else {
            TokenSinkResult::Continue
        }
    }

    /// Where a link goes, if it leads to another page.
    fn address(&self, tag: &Tag) -> Option<String> {
        let to = attribute(tag, "href")?.trim();
        if to.starts_with('#') {
            return None;
        }
        let to = self.base.join(to).ok()?;
        (matches!(to.scheme(), "https" | "http") && to.as_str().len() <= MAX_LINK)
            .then(|| to.into())
    }
}

fn attribute<'t>(tag: &'t Tag, name: &str) -> Option<&'t str> {
    tag.attrs
        .iter()
        .find(|attribute| &*attribute.name.local == name)
        .map(|attribute| &*attribute.value)
}

/// Elements without text for a reader, and those the page hides.
fn left_out(tag: &Tag) -> bool {
    const VOID: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source",
        "track", "wbr",
    ];
    let name: &str = &tag.name;
    if VOID.contains(&name) {
        return false;
    }
    match name {
        "script" | "style" | "noscript" | "template" | "iframe" | "object" | "canvas"
        | "noembed" | "noframes" | "textarea" | "select" => true,
        "svg" | "math" => !tag.self_closing,
        _ => attribute(tag, "hidden").is_some(),
    }
}

/// How the content of `name` is read: as text up to its end tag, or as tags.
fn raw(name: &str) -> TokenSinkResult<()> {
    match name {
        "script" => TokenSinkResult::RawData(RawKind::ScriptData),
        "style" | "iframe" | "noscript" | "noembed" | "noframes" => {
            TokenSinkResult::RawData(RawKind::Rawtext)
        }
        "title" | "textarea" => TokenSinkResult::RawData(RawKind::Rcdata),
        _ => TokenSinkResult::Continue,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(html: &str) -> Text {
        from_html(html, &Url::parse("https://example.org/docs/page").unwrap())
    }

    #[test]
    fn a_page_reads_as_markdown() {
        let page = read(
            "<!doctype html><html><head><title>The\n title</title><style>p{}</style></head><body>\
             <h1>Tomatoes &amp; co</h1><p>Water   them\n <b>daily</b>, see <a href='../soil#a'>the soil\
             </a>.</p><ul><li>One</li><li>Two<br>more</li></ul><pre>a\n  b</pre>\
             <table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>\
             <a href='#top'>Up</a> <a href='javascript:x()'>Run</a><a href='/x'><img></a></body></html>",
        );
        assert_eq!(page.title, "The title");
        assert!(!page.cut);
        assert_eq!(
            page.text,
            "# Tomatoes & co\n\nWater them daily, see [the soil](https://example.org/soil#a).\n\n\
             - One\n- Two\nmore\n\n```\na\n  b\n```\n\nA | B |\n1 | 2 |\n\nUp Run"
        );
    }

    #[test]
    fn what_a_reader_doesnt_see_is_left_out() {
        let page = read(
            "<title>T</title>a<script>if (1 < 2) { '<p>no' }</script><style>no</style>\
             <noscript><p>no</noscript><template><div>no</div></template><svg><title>no</title>\
             <text>no</text></svg><div hidden>no<div>no</div>no</div><!-- no --><iframe>no</iframe>z",
        );
        assert_eq!((page.title.as_str(), page.text.as_str()), ("T", "az"));
    }

    #[test]
    fn a_page_with_a_main_part_is_that_part() {
        let words = "word ".repeat(60);
        let page = read(&format!(
            "<nav>menu</nav><main><p>{words}</main><footer>foot"
        ));
        assert_eq!(page.text, words.trim());
        let page = read("<nav>menu</nav><main>short</main><footer>foot");
        assert_eq!(page.text, "menu\n\nshort\n\nfoot");
    }

    #[test]
    fn the_charset_comes_from_the_site_then_the_page() {
        assert_eq!(decode(b"M\xfcll", Some("iso-8859-1")), "Müll");
        assert_eq!(decode("Müll".as_bytes(), Some("nonsense")), "Müll");
        let own = b"<meta charset=\"windows-1252\">M\xfcll";
        assert!(decode(own, None).ends_with("Müll"));
        assert!(decode(b"M\xfcll", None).starts_with('M'));
    }

    /// Attack: pages made to crash or hang whoever parses them.
    #[test]
    fn hostile_pages_end() {
        let started = Instant::now();
        read(&"<div>".repeat(500_000));
        read(&"<a href=x><b><svg><template>".repeat(100_000));
        read(&"</div></svg></a></pre></main>".repeat(100_000));
        read(&"&".repeat(2_000_000));
        read(&"<!--".repeat(500_000));
        assert!(started.elapsed() < Duration::from_secs(60));
        let attributes: String = (0..600_000).map(|n| format!(" a{n}")).collect();
        let started = Instant::now();
        read(&format!("<p{attributes}>x"));
        assert!(started.elapsed() < LONGEST * 4);
    }

    /// Attack: a small page whose links each write out a long address.
    #[test]
    fn a_small_page_cant_become_a_huge_text() {
        let long = format!("https://evil.example/{}/", "A".repeat(60_000));
        let page = from_html(&"<a href=x>y".repeat(2_000), &Url::parse(&long).unwrap());
        assert!(page.text.len() < 100_000, "{}", page.text.len());
        assert!(page.text.starts_with("yy"));
        let long = format!("https://evil.example/{}/", "A".repeat(1_500));
        let page = from_html(&"<a href=x>y".repeat(20_000), &Url::parse(&long).unwrap());
        assert!(page.cut);
        assert!(page.text.len() < 2 * MAX_TEXT, "{}", page.text.len());
    }

    /// `<main>` in a `<pre>` after spaces, which the next line drops.
    #[test]
    fn odd_nesting_keeps_the_text() {
        for words in ["ä".repeat(300), "word ".repeat(60)] {
            let page = read(&format!("<pre>a   <main>{words}</main>"));
            assert!(page.text.contains(words.trim()), "{}", page.text);
        }
    }
}
