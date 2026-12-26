//! Cursor pagination for list endpoints.
//!
//! A cursor is an opaque, URL-safe token naming a position in the ordered result. The list
//! envelope is `{next, previous, results}` with absolute URLs built by the transport layer
//! ([`Page::next`] and [`Page::previous`] carry the cursor tokens).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub const DEFAULT_PAGE_SIZE: i64 = 100;
pub const MAX_PAGE_SIZE: i64 = 1000;

/// Position and size of the requested page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRequest {
    pub offset: i64,
    pub limit: i64,
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            offset: 0,
            limit: DEFAULT_PAGE_SIZE,
        }
    }
}

/// Encode an offset as a cursor token.
pub fn encode_cursor(offset: i64) -> String {
    URL_SAFE_NO_PAD.encode(format!("at:{offset}"))
}

/// Decode a cursor token (`None` when it is not one of ours).
pub fn decode_cursor(token: &str) -> Option<i64> {
    let raw = URL_SAFE_NO_PAD.decode(token.trim().as_bytes()).ok()?;
    let text = String::from_utf8(raw).ok()?;
    text.strip_prefix("at:")?
        .parse::<i64>()
        .ok()
        .filter(|o| *o >= 0)
}

impl PageRequest {
    /// From the `cursor` and `page_size` query parameters. Unknown cursors start at the
    /// beginning; the page size is clamped to `1..=MAX_PAGE_SIZE`.
    pub fn from_params(cursor: Option<&str>, page_size: Option<&str>) -> Self {
        let offset = cursor.and_then(decode_cursor).unwrap_or(0);
        let limit = page_size
            .and_then(|s| s.trim().parse::<i64>().ok())
            .map(|n| n.clamp(1, MAX_PAGE_SIZE))
            .unwrap_or(DEFAULT_PAGE_SIZE);
        Self { offset, limit }
    }

    /// Turn `limit + 1` fetched rows into a page (the extra row only signals a next page).
    pub fn finish<T>(&self, mut rows: Vec<T>) -> Page<T> {
        let more = rows.len() as i64 > self.limit;
        rows.truncate(self.limit.max(0) as usize);
        Page {
            next: more.then(|| encode_cursor(self.offset + self.limit)),
            previous: (self.offset > 0).then(|| encode_cursor((self.offset - self.limit).max(0))),
            items: rows,
        }
    }

    /// Paginate a list that is already complete in memory.
    pub fn slice<T>(&self, rows: Vec<T>) -> Page<T> {
        let rows: Vec<T> = rows
            .into_iter()
            .skip(self.offset as usize)
            .take(self.limit as usize + 1)
            .collect();
        self.finish(rows)
    }
}

/// One page of results with the cursors of the neighbouring pages.
#[derive(Clone, Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
    pub previous: Option<String>,
}

impl<T> Page<T> {
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(f).collect(),
            next: self.next,
            previous: self.previous,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip_and_pages_link() {
        assert_eq!(decode_cursor(&encode_cursor(300)), Some(300));
        assert_eq!(decode_cursor("garbage!"), None);
        let req = PageRequest::from_params(None, Some("2"));
        let page = req.finish(vec![1, 2, 3]);
        assert_eq!(page.items, vec![1, 2]);
        let next = PageRequest::from_params(page.next.as_deref(), Some("2"));
        assert_eq!(next.offset, 2);
        let last = next.finish(vec![3]);
        assert!(last.next.is_none());
        assert_eq!(decode_cursor(last.previous.as_deref().unwrap()), Some(0));
        assert_eq!(
            PageRequest::from_params(None, Some("5000")).limit,
            MAX_PAGE_SIZE
        );
        assert_eq!(PageRequest::from_params(None, Some("0")).limit, 1);
    }
}
