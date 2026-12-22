//! A list that needs no allocation while it is short.

use std::ops::Deref;

const N: usize = 6;

#[derive(Default)]
pub(super) struct Few<T> {
    len: usize,
    short: [T; N],
    /// Holds everything once there are more than `N`.
    long: Vec<T>,
}

impl<T: Copy + Default> Few<T> {
    #[inline]
    pub(super) fn push(&mut self, x: T) {
        if self.len < N {
            self.short[self.len] = x;
        } else {
            if self.len == N {
                self.long.extend_from_slice(&self.short);
            }
            self.long.push(x);
        }
        self.len += 1;
    }
}

impl<T> Deref for Few<T> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        if self.len <= N {
            &self.short[..self.len]
        } else {
            &self.long
        }
    }
}

impl<T: Copy + Default> FromIterator<T> for Few<T> {
    #[inline]
    fn from_iter<I: IntoIterator<Item = T>>(it: I) -> Few<T> {
        let mut f = Few::default();
        for x in it {
            f.push(x);
        }
        f
    }
}
