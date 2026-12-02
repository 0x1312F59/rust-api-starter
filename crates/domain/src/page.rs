use uuid::Uuid;

/// Sort direction over creation time (== id order, ids are UUID v7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDir {
    Asc,
    #[default]
    Desc,
}

/// Keyset pagination request.
///
/// `after` is the id of the last item of the previous page; the next page
/// starts strictly after it in `dir` order. Keyset pagination is stable under
/// concurrent inserts and costs the same on every page, unlike `OFFSET`.
#[derive(Debug, Clone, Copy)]
pub struct PageRequest {
    pub limit: u64,
    pub after: Option<Uuid>,
    pub dir: SortDir,
}

impl PageRequest {
    pub const DEFAULT_LIMIT: u64 = 20;
    pub const MAX_LIMIT: u64 = 100;

    pub fn new(limit: Option<u64>, after: Option<Uuid>, dir: SortDir) -> Self {
        let limit = limit
            .unwrap_or(Self::DEFAULT_LIMIT)
            .clamp(1, Self::MAX_LIMIT);
        Self { limit, after, dir }
    }

    /// How many rows a backend should fetch: one extra row tells us whether
    /// another page exists without a separate `COUNT(*)`.
    pub fn fetch_limit(&self) -> u64 {
        self.limit + 1
    }
}

impl Default for PageRequest {
    fn default() -> Self {
        Self::new(None, None, SortDir::Desc)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Pass back as `after` to get the next page; `None` on the last page.
    pub next_after: Option<Uuid>,
}

impl<T> Page<T> {
    /// Builds a page from rows fetched with [`PageRequest::fetch_limit`].
    pub fn from_overfetch(mut rows: Vec<T>, req: &PageRequest, id: impl Fn(&T) -> Uuid) -> Self {
        let limit = usize::try_from(req.limit).unwrap_or(usize::MAX);
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next_after = if has_more { rows.last().map(&id) } else { None };
        Self {
            items: rows,
            next_after,
        }
    }

    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(f).collect(),
            next_after: self.next_after,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_is_clamped() {
        assert_eq!(PageRequest::new(Some(0), None, SortDir::Asc).limit, 1);
        assert_eq!(
            PageRequest::new(Some(10_000), None, SortDir::Asc).limit,
            100
        );
        assert_eq!(PageRequest::new(None, None, SortDir::Asc).limit, 20);
    }

    #[test]
    fn overfetch_sets_cursor_only_when_more_rows_exist() {
        let ids: Vec<Uuid> = (0..3).map(|_| Uuid::now_v7()).collect();
        let req = PageRequest::new(Some(2), None, SortDir::Asc);

        let page = Page::from_overfetch(ids.clone(), &req, |id| *id);
        assert_eq!(page.items, ids[..2]);
        assert_eq!(page.next_after, Some(ids[1]));

        let last = Page::from_overfetch(ids[..2].to_vec(), &req, |id| *id);
        assert_eq!(last.next_after, None);
    }
}
