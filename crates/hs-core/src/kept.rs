//! An answer from the disk, kept for a moment.
//!
//! An immediate-mode screen asks its questions on every frame, and some of
//! them were put to the disk each time: is there a `.git` here, what does
//! `workspaces.toml` say, which collections are in this folder. Each is a
//! system call or a file read sixty times a second for an answer that
//! changes a few times a day - and on a network path or a sleeping disk
//! it is the frame that waits (BUG-0089). [`Kept`] holds the answer for a
//! short time and asks again after it, so a frame costs a map lookup and a
//! change on disk still shows within the time given.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// Answers by key, each good for `ttl` after it was asked for.
pub struct Kept<K, V> {
    ttl: Duration,
    held: HashMap<K, (Instant, V)>,
}

impl<K: Hash + Eq + Clone, V: Clone> Kept<K, V> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            held: HashMap::new(),
        }
    }

    /// The answer for `key`: the kept one while it is younger than the
    /// time given, else `ask`'s, which is kept from `now`.
    pub fn get(&mut self, key: &K, now: Instant, ask: impl FnOnce() -> V) -> V {
        if let Some((at, v)) = self.held.get(key)
            && now.saturating_duration_since(*at) < self.ttl
        {
            return v.clone();
        }
        let v = ask();
        self.held.insert(key.clone(), (now, v.clone()));
        v
    }

    /// Forget `key`'s answer: its next `get` asks again. For the moment
    /// the app itself changed what that answer is about.
    pub fn forget(&mut self, key: &K) {
        self.held.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second frame asks nothing; the first frame after the time given
    /// asks once more; another key is its own question; and `forget`
    /// makes that key's next frame ask whatever the clock says, and no
    /// other key's.
    #[test]
    fn an_answer_is_asked_for_once_in_its_time_and_again_after_it() {
        let mut kept: Kept<&str, u32> = Kept::new(Duration::from_secs(1));
        let t0 = Instant::now();
        let mut asked = 0;
        let mut ask = |kept: &mut Kept<&str, u32>, key: &'static str, at: Instant| {
            kept.get(&key, at, || {
                asked += 1;
                asked
            })
        };
        assert_eq!(ask(&mut kept, "a", t0), 1);
        for ms in [0, 16, 500, 999] {
            assert_eq!(ask(&mut kept, "a", t0 + Duration::from_millis(ms)), 1);
        }
        assert_eq!(ask(&mut kept, "b", t0), 2, "another key is asked for");
        assert_eq!(ask(&mut kept, "a", t0 + Duration::from_millis(1000)), 3);
        assert_eq!(ask(&mut kept, "a", t0 + Duration::from_millis(1500)), 3);
        kept.forget(&"a");
        assert_eq!(ask(&mut kept, "a", t0 + Duration::from_millis(1501)), 4);
        assert_eq!(ask(&mut kept, "b", t0 + Duration::from_millis(500)), 2);
    }
}
