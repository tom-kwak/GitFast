//! An append-only list kept as shared pages. The history grows one page at
//! a time: appending a page to a [`Paged`] copies a few pointers, where a
//! `Vec` would copy every commit loaded so far (and every string in them).
//! On an 80 000-commit history that copy left about 600 MB of freed large
//! blocks held by the macOS allocator while scrolling.

use std::ops::Index;
use std::sync::Arc;

/// Items in order, stored as shared pages: cloning shares them, and
/// [`Self::push`] appends without touching the pages already there.
#[derive(Debug)]
pub struct Paged<T> {
    pages: Vec<Arc<[T]>>,
    /// Index of each page's first item.
    starts: Vec<usize>,
    len: usize,
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            starts: Vec::new(),
            len: 0,
        }
    }
}

impl<T> Clone for Paged<T> {
    fn clone(&self) -> Self {
        Self {
            pages: self.pages.clone(),
            starts: self.starts.clone(),
            len: self.len,
        }
    }
}

impl<T> From<Vec<T>> for Paged<T> {
    fn from(items: Vec<T>) -> Self {
        let mut paged = Self::default();
        paged.push(items);
        paged
    }
}

impl<T> Paged<T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends `items` as one page (nothing for an empty one).
    pub fn push(&mut self, items: Vec<T>) {
        if items.is_empty() {
            return;
        }
        self.starts.push(self.len);
        self.len += items.len();
        self.pages.push(items.into());
    }

    /// The pages of `self` followed by those of `more`, shared.
    pub fn extended(&self, more: Vec<T>) -> Self {
        let mut paged = self.clone();
        paged.push(more);
        paged
    }

    pub fn get(&self, i: usize) -> Option<&T> {
        if i >= self.len {
            return None;
        }
        // The last page starting at or before `i`.
        let page = self.starts.partition_point(|&start| start <= i) - 1;
        self.pages[page].get(i - self.starts[page])
    }

    pub fn first(&self) -> Option<&T> {
        self.pages.first().and_then(|p| p.first())
    }

    pub fn last(&self) -> Option<&T> {
        self.pages.last().and_then(|p| p.last())
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + Clone {
        self.pages.iter().flat_map(|p| p.iter())
    }

    /// Number of pages (tests, memory reports).
    #[cfg(test)]
    pub fn pages(&self) -> usize {
        self.pages.len()
    }
}

impl<T> Index<usize> for Paged<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        match self.get(i) {
            Some(item) => item,
            None => panic!("index {i} out of range for a list of {}", self.len),
        }
    }
}

/// Equal items in the same order, however they are split into pages.
impl<T: PartialEq> PartialEq for Paged<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl<T: Eq> Eq for Paged<T> {}

#[cfg(test)]
mod tests {
    use super::*;

    fn paged(pages: &[&[u32]]) -> Paged<u32> {
        let mut p = Paged::default();
        for page in pages {
            p.push(page.to_vec());
        }
        p
    }

    #[test]
    fn indexes_across_pages_like_one_list() {
        let p = paged(&[&[0, 1, 2], &[], &[3], &[4, 5]]);
        assert_eq!(p.len(), 6);
        assert_eq!(p.pages(), 3, "an empty page is not kept");
        for i in 0..6 {
            assert_eq!(p.get(i), Some(&(i as u32)));
            assert_eq!(p[i], i as u32);
        }
        assert_eq!(p.get(6), None);
        assert_eq!(p.first(), Some(&0));
        assert_eq!(p.last(), Some(&5));
        assert_eq!(p.iter().copied().collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
        assert_eq!(p.iter().next_back(), Some(&5));
    }

    #[test]
    fn an_empty_list_has_nothing() {
        let p = Paged::<u32>::default();
        assert!(p.is_empty());
        assert_eq!(p.get(0), None);
        assert_eq!(p.first(), None);
        assert_eq!(p.last(), None);
        assert_eq!(p.iter().count(), 0);
    }

    #[test]
    fn extending_shares_the_pages_already_there() {
        let a = paged(&[&[1, 2]]);
        let b = a.extended(vec![3]);
        assert_eq!(a.len(), 2, "the original is left as it was");
        assert!(Arc::ptr_eq(&a.pages[0], &b.pages[0]));
        assert_eq!(b.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn lists_are_equal_by_their_items_not_their_pages() {
        assert_eq!(paged(&[&[1, 2, 3]]), paged(&[&[1], &[2, 3]]));
        assert_ne!(paged(&[&[1, 2]]), paged(&[&[1, 2, 3]]));
        assert_ne!(paged(&[&[1, 2]]), paged(&[&[2, 1]]));
    }
}
