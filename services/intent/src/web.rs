#![forbid(unsafe_code)]

/// Maximum number of web search results returned per query.
pub const MAX_WEB_RESULTS: usize = 4;

/// Maximum UTF-8 bytes for a result title.
pub const MAX_RESULT_TITLE: usize = 64;

/// Maximum UTF-8 bytes for a result source/domain label.
pub const MAX_RESULT_SOURCE: usize = 40;

/// Maximum UTF-8 bytes for a result snippet.
pub const MAX_RESULT_SNIPPET: usize = 120;

/// Fixed-capacity UTF-8 text buffer requiring zero heap allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedStr<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> FixedStr<N> {
    /// Creates an empty [`FixedStr`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    /// Copies as many complete UTF-8 characters from `text` as fit within `N` bytes.
    #[must_use]
    pub fn from_str_truncating(text: &str) -> Self {
        let mut out = Self::empty();
        let mut end = text.len().min(N);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        out.bytes[..end].copy_from_slice(&text.as_bytes()[..end]);
        out.len = end;
        out
    }

    /// Returns the stored UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

/// A single structured search result returned by an isolated `Internet-Only` [`WebSearchBroker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebResult {
    title: FixedStr<MAX_RESULT_TITLE>,
    source: FixedStr<MAX_RESULT_SOURCE>,
    snippet: FixedStr<MAX_RESULT_SNIPPET>,
}

impl WebResult {
    /// Creates a new [`WebResult`].
    #[must_use]
    pub fn new(title: &str, source: &str, snippet: &str) -> Self {
        Self {
            title: FixedStr::from_str_truncating(title),
            source: FixedStr::from_str_truncating(source),
            snippet: FixedStr::from_str_truncating(snippet),
        }
    }

    /// Result headline.
    #[must_use]
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// Source domain or site label.
    #[must_use]
    pub fn source(&self) -> &str {
        self.source.as_str()
    }

    /// Short preview snippet.
    #[must_use]
    pub fn snippet(&self) -> &str {
        self.snippet.as_str()
    }
}

/// Fixed-capacity list of structured web search results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebSearchResults {
    items: [Option<WebResult>; MAX_WEB_RESULTS],
    len: usize,
}

impl WebSearchResults {
    /// Creates an empty result set.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            items: [None; MAX_WEB_RESULTS],
            len: 0,
        }
    }

    /// Appends a result if capacity remains.
    pub fn push(&mut self, item: WebResult) {
        if self.len < MAX_WEB_RESULTS {
            self.items[self.len] = Some(item);
            self.len += 1;
        }
    }

    /// Number of returned results.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no results were returned.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Iterates over returned [`WebResult`] items.
    pub fn iter(&self) -> impl Iterator<Item = &WebResult> {
        self.items[..self.len].iter().flatten()
    }
}

/// Isolated `Internet-Only` web search boundary.
///
/// The offline intent classifier never invokes this trait while the user is typing;
/// it is only called when the user explicitly confirms a `WebSearch` intent.
pub trait WebSearchBroker {
    /// Executes a web search query and returns structured results.
    fn search(&self, query: &str) -> WebSearchResults;
}

/// Deterministic offline [`WebSearchBroker`] fake for unit tests and local Linux simulation.
#[derive(Clone, Copy, Debug, Default)]
pub struct FkWebSearchBroker;

impl FkWebSearchBroker {
    /// Creates a new deterministic [`FkWebSearchBroker`].
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl WebSearchBroker for FkWebSearchBroker {
    fn search(&self, query: &str) -> WebSearchResults {
        let mut results = WebSearchResults::empty();
        if contains_ascii_ci(query, "pfannkuchen") || contains_ascii_ci(query, "pancake") {
            results.push(WebResult::new(
                "Klassische Pfannkuchen – Grundrezept (15 Min)",
                "kochbuch.example",
                "200 g Mehl, 2 Eier, 300 ml Milch, 1 Prise Salz. Glatt ruehren und goldbraun ausbacken.",
            ));
            results.push(WebResult::new(
                "Fluffige American Pancakes mit Ahornsirup",
                "backstube.example",
                "Mit Backpulver und Buttermilch fuer extra lockere Pfannkuchen zum Fruehstueck.",
            ));
            results.push(WebResult::new(
                "Vegane Pfannkuchen ohne Ei – Schnell & Einfach",
                "pflanzenkueche.example",
                "Mehl, Hafermilch, Mineralwasser und etwas Oel ergeben duenne, elastische Crêpes.",
            ));
            return results;
        }

        if contains_ascii_ci(query, "wetter") || contains_ascii_ci(query, "weather") {
            results.push(WebResult::new(
                "Wettervorhersage – Heute & Morgen",
                "wetter.example",
                "Meist freundlich, 16 °C, leichter Wind aus West, Regenwahrscheinlichkeit 10 %.",
            ));
            results.push(WebResult::new(
                "7-Tage-Trend & Regenradar",
                "meteo.example",
                "Stabile Hochdrucklage bis zum Wochenende mit milden Temperaturen.",
            ));
            return results;
        }

        results.push(WebResult::new(
            "Web-Ergebnis (Isolated Internet-Only Broker)",
            "search.badger.example",
            "Live web results would be fetched via the isolated Internet-Only NetCap service.",
        ));
        results.push(WebResult::new(
            "Enzyklopaedie & Ueberblick",
            "wiki.example",
            "Zusammenfassung, Definitionen und weiterfuehrende Artikel zu deiner Suchanfrage.",
        ));
        results
    }
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return false;
    }
    for start in 0..=(h.len() - n.len()) {
        let mut matched = true;
        for i in 0..n.len() {
            if !h[start + i].eq_ignore_ascii_case(&n[i]) {
                matched = false;
                break;
            }
        }
        if matched {
            return true;
        }
    }
    false
}
