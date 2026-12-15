use super::verse_key::VerseKey;

pub const MAX_HISTORY_ENTRIES: usize = 50;
pub const HISTORY_DROPDOWN_LIMIT: usize = 10;
pub const SEQUENTIAL_DWELL_THRESHOLD_MS: u64 = 5_000;
pub const SAME_CHAPTER_JUMP_VERSE_DELTA: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationKind {
    Jump,
    SequentialStep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationHistory {
    entries: Vec<VerseKey>,
    cursor: usize,
    current_entered_at_ms: u64,
    current_interacted: bool,
    current_from_sequential_step: bool,
    max_entries: usize,
    dwell_threshold_ms: u64,
}

impl NavigationHistory {
    pub fn new(initial: VerseKey, now_ms: u64) -> Self {
        Self {
            entries: vec![initial],
            cursor: 0,
            current_entered_at_ms: now_ms,
            current_interacted: false,
            current_from_sequential_step: false,
            max_entries: MAX_HISTORY_ENTRIES,
            dwell_threshold_ms: SEQUENTIAL_DWELL_THRESHOLD_MS,
        }
    }

    pub fn from_persisted(
        mut entries: Vec<VerseKey>,
        cursor: usize,
        current_fallback: VerseKey,
        now_ms: u64,
    ) -> Self {
        if entries.is_empty() {
            return Self::new(current_fallback, now_ms);
        }

        let max_entries = MAX_HISTORY_ENTRIES;
        let mut cursor = cursor.min(entries.len() - 1);
        Self::trim_entries_keeping_cursor(&mut entries, &mut cursor, max_entries);

        if entries[cursor] != current_fallback {
            if entries[cursor].book == current_fallback.book
                && entries[cursor].chapter == current_fallback.chapter
            {
                entries[cursor] = current_fallback;
            } else {
                entries.truncate(cursor + 1);
                entries.push(current_fallback);
                cursor = entries.len() - 1;
                Self::trim_entries_keeping_cursor(&mut entries, &mut cursor, max_entries);
            }
        }

        Self {
            entries,
            cursor,
            current_entered_at_ms: now_ms,
            current_interacted: false,
            current_from_sequential_step: false,
            max_entries,
            dwell_threshold_ms: SEQUENTIAL_DWELL_THRESHOLD_MS,
        }
    }

    fn trim_entries_keeping_cursor(
        entries: &mut Vec<VerseKey>,
        cursor: &mut usize,
        max_entries: usize,
    ) {
        if max_entries == 0 {
            entries.clear();
            *cursor = 0;
            return;
        }
        if entries.len() > max_entries {
            let overflow = entries.len() - max_entries;
            let drain_front = overflow.min(*cursor);
            if drain_front > 0 {
                entries.drain(0..drain_front);
                *cursor -= drain_front;
            }
            if entries.len() > max_entries {
                entries.truncate(max_entries);
                *cursor = (*cursor).min(entries.len() - 1);
            }
        }
    }

    fn trim_tail_excess(&mut self) {
        if self.entries.len() > self.max_entries {
            let overflow = self.entries.len() - self.max_entries;
            self.entries.drain(0..overflow);
            self.cursor = self.cursor.saturating_sub(overflow);
        }
    }

    pub fn update_current_verse(&mut self, verse: u32) {
        if let Some(cur) = self.entries.get_mut(self.cursor) {
            cur.verse = verse.max(1);
            self.current_interacted = true;
        }
    }

    pub fn mark_interacted(&mut self) {
        self.current_interacted = true;
    }

    pub fn record_navigation(&mut self, vk: VerseKey, kind: NavigationKind, now_ms: u64) {
        if self.entries.is_empty() {
            self.entries.push(vk);
            self.cursor = 0;
            self.current_entered_at_ms = now_ms;
            self.current_interacted = false;
            self.current_from_sequential_step = kind == NavigationKind::SequentialStep;
            return;
        }

        let cur = &self.entries[self.cursor];
        if *cur == vk {
            return;
        }

        if cur.book == vk.book && cur.chapter == vk.chapter {
            if kind == NavigationKind::Jump
                && cur.verse.abs_diff(vk.verse) >= SAME_CHAPTER_JUMP_VERSE_DELTA
            {
                self.entries.truncate(self.cursor + 1);
                self.entries.push(vk);
                self.cursor = self.entries.len() - 1;
                self.trim_tail_excess();
                self.current_entered_at_ms = now_ms;
                self.current_interacted = false;
                self.current_from_sequential_step = false;
            } else {
                self.entries[self.cursor] = vk;
            }
            return;
        }

        self.entries.truncate(self.cursor + 1);

        let elapsed = now_ms.saturating_sub(self.current_entered_at_ms);
        let should_coalesce = kind == NavigationKind::SequentialStep
            && self.current_from_sequential_step
            && !self.current_interacted
            && elapsed < self.dwell_threshold_ms;

        if should_coalesce {
            if self.cursor > 0
                && self.entries[self.cursor - 1].book == vk.book
                && self.entries[self.cursor - 1].chapter == vk.chapter
            {
                self.entries.pop();
                self.cursor -= 1;
                self.current_entered_at_ms = now_ms;
                self.current_interacted = false;
                self.current_from_sequential_step = false;
            } else {
                self.entries[self.cursor] = vk;
                self.current_entered_at_ms = now_ms;
                self.current_interacted = false;
                self.current_from_sequential_step = true;
            }
        } else {
            self.entries.push(vk);
            self.cursor = self.entries.len() - 1;
            self.trim_tail_excess();
            self.current_entered_at_ms = now_ms;
            self.current_interacted = false;
            self.current_from_sequential_step = kind == NavigationKind::SequentialStep;
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.entries.is_empty() && self.cursor > 0
    }

    pub fn can_go_forward(&self) -> bool {
        !self.entries.is_empty() && self.cursor + 1 < self.entries.len()
    }

    pub fn peek_back(&self) -> Option<&VerseKey> {
        if self.can_go_back() {
            self.entries.get(self.cursor - 1)
        } else {
            None
        }
    }

    pub fn peek_forward(&self) -> Option<&VerseKey> {
        if self.can_go_forward() {
            self.entries.get(self.cursor + 1)
        } else {
            None
        }
    }

    pub fn back_items(&self, limit: usize) -> Vec<(usize, VerseKey)> {
        if !self.can_go_back() || limit == 0 {
            return Vec::new();
        }
        (0..self.cursor)
            .rev()
            .take(limit)
            .map(|idx| (idx, self.entries[idx].clone()))
            .collect()
    }

    pub fn forward_items(&self, limit: usize) -> Vec<(usize, VerseKey)> {
        if !self.can_go_forward() || limit == 0 {
            return Vec::new();
        }
        ((self.cursor + 1)..self.entries.len())
            .take(limit)
            .map(|idx| (idx, self.entries[idx].clone()))
            .collect()
    }

    pub fn go_back(&mut self, now_ms: u64) -> Option<VerseKey> {
        if !self.can_go_back() {
            return None;
        }
        self.go_to_index(self.cursor - 1, now_ms)
    }

    pub fn go_forward(&mut self, now_ms: u64) -> Option<VerseKey> {
        if !self.can_go_forward() {
            return None;
        }
        self.go_to_index(self.cursor + 1, now_ms)
    }

    pub fn go_to_index(&mut self, target_idx: usize, now_ms: u64) -> Option<VerseKey> {
        if target_idx >= self.entries.len() {
            return None;
        }
        self.cursor = target_idx;
        self.current_entered_at_ms = now_ms;
        self.current_interacted = false;
        self.current_from_sequential_step = false;
        Some(self.entries[self.cursor].clone())
    }

    pub fn reset_to(&mut self, vk: VerseKey, now_ms: u64) {
        self.entries.clear();
        self.entries.push(vk);
        self.cursor = 0;
        self.current_entered_at_ms = now_ms;
        self.current_interacted = false;
        self.current_from_sequential_step = false;
    }

    pub fn sync_tip_if_single_or_empty(&mut self, vk: VerseKey, now_ms: u64) {
        if self.entries.len() <= 1 {
            self.reset_to(vk, now_ms);
        }
    }

    pub fn entries(&self) -> &[VerseKey] {
        &self.entries
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn current(&self) -> Option<&VerseKey> {
        self.entries.get(self.cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vk(book: &str, ch: u32, v: u32) -> VerseKey {
        VerseKey::new(book, ch, v)
    }

    #[test]
    fn test_basic_jumps_back_forward_branching_and_duplicates() {
        let mut h = NavigationHistory::new(vk("John", 1, 1), 1_000);
        assert!(!h.can_go_back());
        assert!(!h.can_go_forward());

        // Duplicate jump is a no-op
        h.record_navigation(vk("John", 1, 1), NavigationKind::Jump, 2_000);
        assert_eq!(h.entries().len(), 1);

        h.record_navigation(vk("Romans", 8, 28), NavigationKind::Jump, 3_000);
        h.record_navigation(vk("Psalms", 23, 1), NavigationKind::Jump, 4_000);
        assert_eq!(h.entries().len(), 3);
        assert_eq!(h.cursor(), 2);
        assert_eq!(h.peek_back(), Some(&vk("Romans", 8, 28)));
        assert_eq!(h.peek_forward(), None);

        assert_eq!(h.go_back(5_000), Some(vk("Romans", 8, 28)));
        assert_eq!(h.cursor(), 1);
        assert_eq!(h.peek_back(), Some(&vk("John", 1, 1)));
        assert_eq!(h.peek_forward(), Some(&vk("Psalms", 23, 1)));

        assert_eq!(h.go_forward(6_000), Some(vk("Psalms", 23, 1)));
        assert_eq!(h.cursor(), 2);

        // Go back and branch to a new passage: forward history is truncated
        assert_eq!(h.go_back(7_000), Some(vk("Romans", 8, 28)));
        h.record_navigation(vk("Genesis", 1, 1), NavigationKind::Jump, 8_000);
        assert!(!h.can_go_forward());
        assert_eq!(
            h.entries(),
            &[vk("John", 1, 1), vk("Romans", 8, 28), vk("Genesis", 1, 1)]
        );
    }

    #[test]
    fn test_same_chapter_verse_clicks_update_in_place_and_preserve_forward() {
        let mut h = NavigationHistory::new(vk("John", 1, 1), 1_000);
        h.record_navigation(vk("Romans", 8, 1), NavigationKind::Jump, 2_000);
        h.record_navigation(vk("Psalms", 23, 1), NavigationKind::Jump, 3_000);

        // Go back to Romans 8:1
        assert_eq!(h.go_back(4_000), Some(vk("Romans", 8, 1)));
        assert!(h.can_go_forward());

        // Clicking verses in the same chapter updates current entry in place without
        // creating new history entries or truncating forward history
        h.update_current_verse(28);
        h.update_current_verse(38);
        assert_eq!(h.entries().len(), 3);
        assert_eq!(h.current(), Some(&vk("Romans", 8, 38)));
        assert!(h.can_go_forward());
        assert_eq!(h.peek_forward(), Some(&vk("Psalms", 23, 1)));

        // Moving forward and then back lands on Romans 8:38
        assert_eq!(h.go_forward(5_000), Some(vk("Psalms", 23, 1)));
        assert_eq!(h.go_back(6_000), Some(vk("Romans", 8, 38)));
    }

    #[test]
    fn test_same_chapter_explicit_jump_distance_rule() {
        let mut h = NavigationHistory::new(vk("Psalms", 119, 1), 1_000);

        // Nearby same-chapter jump (< 10 verses) updates in place
        h.record_navigation(vk("Psalms", 119, 5), NavigationKind::Jump, 2_000);
        assert_eq!(h.entries().len(), 1);
        assert_eq!(h.current(), Some(&vk("Psalms", 119, 5)));

        // Distant same-chapter jump (>= 10 verses) pushes a new entry
        h.record_navigation(vk("Psalms", 119, 105), NavigationKind::Jump, 3_000);
        assert_eq!(h.entries(), &[vk("Psalms", 119, 5), vk("Psalms", 119, 105)]);
        assert_eq!(h.cursor(), 1);
    }

    #[test]
    fn test_rapid_sequential_chapter_flips_coalesce_option_a() {
        let mut h = NavigationHistory::new(vk("Romans", 8, 28), 1_000);
        // Jump to Genesis 1
        h.record_navigation(vk("Genesis", 1, 1), NavigationKind::Jump, 2_000);
        // Flip Gen 1 -> 2 -> 3 -> 4 rapidly (< 5s apart)
        // First step after a Jump pushes Gen 2 (preserving Gen 1 starting chapter),
        // and subsequent rapid steps coalesce Gen 2 -> 3 -> 4 in place.
        h.record_navigation(vk("Genesis", 2, 1), NavigationKind::SequentialStep, 3_000);
        h.record_navigation(vk("Genesis", 3, 1), NavigationKind::SequentialStep, 4_000);
        h.record_navigation(vk("Genesis", 4, 1), NavigationKind::SequentialStep, 5_000);

        assert_eq!(
            h.entries(),
            &[vk("Romans", 8, 28), vk("Genesis", 1, 1), vk("Genesis", 4, 1)]
        );
        assert_eq!(h.cursor(), 2);
    }

    #[test]
    fn test_dwelling_or_interacting_preserves_sequential_chapter() {
        let mut h = NavigationHistory::new(vk("Genesis", 1, 1), 1_000);
        h.record_navigation(vk("Genesis", 2, 1), NavigationKind::SequentialStep, 2_000);
        // Dwell >= 5s on Genesis 2 before stepping to Genesis 3
        h.record_navigation(vk("Genesis", 3, 1), NavigationKind::SequentialStep, 7_500);
        assert_eq!(
            h.entries(),
            &[vk("Genesis", 1, 1), vk("Genesis", 2, 1), vk("Genesis", 3, 1)]
        );

        // Interact (e.g., verse click or bookmark) on Genesis 3, then step rapidly (< 5s)
        h.update_current_verse(16);
        h.record_navigation(vk("Genesis", 4, 1), NavigationKind::SequentialStep, 8_000);
        assert_eq!(
            h.entries(),
            &[
                vk("Genesis", 1, 1),
                vk("Genesis", 2, 1),
                vk("Genesis", 3, 16),
                vk("Genesis", 4, 1)
            ]
        );
    }

    #[test]
    fn test_rapid_bounce_back_collapses_cleanly() {
        let mut h = NavigationHistory::new(vk("John", 8, 12), 1_000);
        h.record_navigation(vk("John", 9, 1), NavigationKind::SequentialStep, 2_000);
        // Immediately step back to John 8 within 5s
        h.record_navigation(vk("John", 8, 1), NavigationKind::SequentialStep, 3_000);

        assert_eq!(h.entries(), &[vk("John", 8, 12)]);
        assert_eq!(h.cursor(), 0);
        assert!(!h.can_go_back());
    }

    #[test]
    fn test_dropdown_items_limit_ordering_and_direct_jump() {
        let mut h = NavigationHistory::new(vk("Genesis", 1, 1), 0);
        for ch in 2..=14 {
            h.record_navigation(vk("Genesis", ch, 1), NavigationKind::Jump, ch as u64 * 10_000);
        }
        assert_eq!(h.entries().len(), 14);

        let back = h.back_items(HISTORY_DROPDOWN_LIMIT);
        assert_eq!(back.len(), 10);
        // Most recent back item first (Genesis 13 at index 12 down to Genesis 4 at index 3)
        assert_eq!(back[0], (12, vk("Genesis", 13, 1)));
        assert_eq!(back[9], (3, vk("Genesis", 4, 1)));

        // Direct jump to 4th back item (index 9 -> Genesis 10) preserves Forward history
        let target_idx = back[3].0;
        assert_eq!(target_idx, 9);
        assert_eq!(h.go_to_index(target_idx, 200_000), Some(vk("Genesis", 10, 1)));
        assert!(h.can_go_forward());

        let fwd = h.forward_items(HISTORY_DROPDOWN_LIMIT);
        assert_eq!(
            fwd,
            vec![
                (10, vk("Genesis", 11, 1)),
                (11, vk("Genesis", 12, 1)),
                (12, vk("Genesis", 13, 1)),
                (13, vk("Genesis", 14, 1)),
            ]
        );
    }

    #[test]
    fn test_max_entries_cap_and_from_persisted_reconciliation() {
        let mut h = NavigationHistory::new(vk("Psalms", 1, 1), 0);
        for ch in 2..=65 {
            h.record_navigation(vk("Psalms", ch, 1), NavigationKind::Jump, ch as u64 * 10_000);
        }
        assert_eq!(h.entries().len(), MAX_HISTORY_ENTRIES);
        assert_eq!(h.cursor(), MAX_HISTORY_ENTRIES - 1);
        assert_eq!(h.entries().first(), Some(&vk("Psalms", 16, 1)));
        assert_eq!(h.current(), Some(&vk("Psalms", 65, 1)));

        // Persisted reconciliation: same chapter updates verse in place
        let persisted = vec![vk("John", 1, 1), vk("Romans", 8, 1), vk("Acts", 2, 1)];
        let restored_same_chap =
            NavigationHistory::from_persisted(persisted.clone(), 1, vk("Romans", 8, 28), 5_000);
        assert_eq!(
            restored_same_chap.entries(),
            &[vk("John", 1, 1), vk("Romans", 8, 28), vk("Acts", 2, 1)]
        );
        assert_eq!(restored_same_chap.cursor(), 1);

        // Persisted reconciliation: different chapter appends after cursor and truncates stale tail
        let restored_diff_chap =
            NavigationHistory::from_persisted(persisted, 1, vk("Hebrews", 11, 1), 5_000);
        assert_eq!(
            restored_diff_chap.entries(),
            &[vk("John", 1, 1), vk("Romans", 8, 1), vk("Hebrews", 11, 1)]
        );
        assert_eq!(restored_diff_chap.cursor(), 2);

        // Empty persisted entries falls back to single entry
        let restored_empty =
            NavigationHistory::from_persisted(Vec::new(), 4, vk("Luke", 2, 1), 5_000);
        assert_eq!(restored_empty.entries(), &[vk("Luke", 2, 1)]);
        assert_eq!(restored_empty.cursor(), 0);
    }
}
