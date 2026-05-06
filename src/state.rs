pub const MAX_CH: usize = 128;
pub const MAX_AMP_IC: usize = 64;

pub struct AppState {
    pub ch_n: usize,
    pub amp_ic_n: usize,
    ch_soft_mute: Vec<bool>,
    ch_amp: Vec<f32>,
    amp_ic_hard_mute: Vec<bool>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            ch_n: 16,
            amp_ic_n: 8,
            ch_soft_mute: vec![true; MAX_CH],
            ch_amp: vec![0.2; MAX_CH],
            amp_ic_hard_mute: vec![true; MAX_AMP_IC],
        }
    }

    pub fn ch_is_silent(&self, ch: usize) -> bool {
        self.ch_soft_mute[ch] || self.ch_amp[ch] <= 0.0
    }

    pub fn amp_ic_should_be_muted(&self, amp_ic: usize) -> bool {
        let ch0 = amp_ic * 2;
        let ch1 = amp_ic * 2 + 1;
        let s0 = ch0 >= self.ch_n || self.ch_is_silent(ch0);
        let s1 = ch1 >= self.ch_n || self.ch_is_silent(ch1);
        s0 && s1
    }

    /// Returns H command string if state changed, None otherwise.
    pub fn sync_hard_mute_ic(&mut self, amp_ic: usize) -> Option<String> {
        if amp_ic >= MAX_AMP_IC {
            return None;
        }
        let desired = self.amp_ic_should_be_muted(amp_ic);
        if self.amp_ic_hard_mute[amp_ic] != desired {
            self.amp_ic_hard_mute[amp_ic] = desired;
            Some(format!("H {} {}", amp_ic, if desired { 1 } else { 0 }))
        } else {
            None
        }
    }

    pub fn compute_groups(&self) -> (Vec<usize>, Vec<usize>) {
        let n_boards = (self.ch_n / 8).max(1);
        let mut group_a = Vec::new();
        let mut group_b = Vec::new();
        for b in 0..n_boards {
            let base = b * 8;
            for ch in base..base + 4 {
                if ch < self.ch_n {
                    group_a.push(ch);
                }
            }
            for ch in base + 4..base + 8 {
                if ch < self.ch_n {
                    group_b.push(ch);
                }
            }
        }
        (group_a, group_b)
    }

    /// Generate commands to switch groups with correct HW/SW mute ordering.
    /// Returns Vec of command strings to send in order.
    pub fn activate_group_cmds(
        &mut self,
        active_chs: &[usize],
        inactive_chs: &[usize],
    ) -> Vec<String> {
        let mut cmds = Vec::new();

        let mut inactive_ics: Vec<usize> = inactive_chs
            .iter()
            .map(|&ch| ch / 2)
            .filter(|&ic| ic < self.amp_ic_n)
            .collect();
        inactive_ics.sort_unstable();
        inactive_ics.dedup();

        let mut active_ics: Vec<usize> = active_chs
            .iter()
            .map(|&ch| ch / 2)
            .filter(|&ic| ic < self.amp_ic_n)
            .collect();
        active_ics.sort_unstable();
        active_ics.dedup();

        // Phase 1: deactivate inactive (soft mute → hard mute)
        let mut sorted_inactive = inactive_chs.to_vec();
        sorted_inactive.sort_unstable();
        for ch in &sorted_inactive {
            self.ch_soft_mute[*ch] = true;
            cmds.push(format!("M {} 1", ch));
        }
        for ic in &inactive_ics {
            if let Some(cmd) = self.sync_hard_mute_ic(*ic) {
                cmds.push(cmd);
            }
        }

        // Phase 2: activate active (hard unmute → soft unmute)
        for ic in &active_ics {
            if self.amp_ic_hard_mute[*ic] {
                self.amp_ic_hard_mute[*ic] = false;
                cmds.push(format!("H {} 0", ic));
            }
        }
        let mut sorted_active = active_chs.to_vec();
        sorted_active.sort_unstable();
        for ch in &sorted_active {
            self.ch_soft_mute[*ch] = false;
            cmds.push(format!("M {} 0", ch));
        }

        cmds
    }

    /// Set soft mute for a channel; returns commands to send.
    pub fn set_soft_mute_cmds(&mut self, ch: usize, mute: bool) -> Vec<String> {
        let mut cmds = Vec::new();
        let amp_ic = ch / 2;
        if !mute {
            self.ch_soft_mute[ch] = false;
            if let Some(cmd) = self.sync_hard_mute_ic(amp_ic) {
                cmds.push(cmd);
            }
            cmds.push(format!("M {} 0", ch));
        } else {
            self.ch_soft_mute[ch] = true;
            cmds.push(format!("M {} 1", ch));
            if let Some(cmd) = self.sync_hard_mute_ic(amp_ic) {
                cmds.push(cmd);
            }
        }
        cmds
    }

    /// Set amplitude for a channel; returns commands to send.
    pub fn set_amp_cmds(&mut self, ch: usize, amp: f32) -> Vec<String> {
        let mut cmds = Vec::new();
        let amp = amp.clamp(0.0, 1.0);
        let amp_ic = ch / 2;
        let was_silent = self.ch_is_silent(ch);
        self.ch_amp[ch] = amp;
        let is_silent = self.ch_is_silent(ch);

        if was_silent && !is_silent {
            // silent → active: hard unmute first
            if let Some(cmd) = self.sync_hard_mute_ic(amp_ic) {
                cmds.push(cmd);
            }
            cmds.push(format!("A {} {:.4}", ch, amp));
        } else {
            // active→active or active→silent: set amp first
            cmds.push(format!("A {} {:.4}", ch, amp));
            if let Some(cmd) = self.sync_hard_mute_ic(amp_ic) {
                cmds.push(cmd);
            }
        }
        cmds
    }

    pub fn unmute_all_cmds(&mut self) -> Vec<String> {
        let mut cmds = Vec::new();
        for ic in 0..self.amp_ic_n {
            if self.amp_ic_hard_mute[ic] {
                self.amp_ic_hard_mute[ic] = false;
                cmds.push(format!("H {} 0", ic));
            }
        }
        for ch in 0..self.ch_n {
            self.ch_soft_mute[ch] = false;
            cmds.push(format!("M {} 0", ch));
        }
        cmds
    }

    pub fn mute_all_cmds(&mut self) -> Vec<String> {
        let mut cmds = Vec::new();
        for ch in 0..self.ch_n {
            self.ch_soft_mute[ch] = true;
            cmds.push(format!("M {} 1", ch));
        }
        for ic in 0..self.amp_ic_n {
            if !self.amp_ic_hard_mute[ic] {
                self.amp_ic_hard_mute[ic] = true;
                cmds.push(format!("H {} 1", ic));
            }
        }
        cmds
    }

    pub fn apply_amp_all_cmds(&mut self, amp: f32) -> Vec<String> {
        let amp = amp.clamp(0.0, 1.0);
        let mut cmds = Vec::new();
        for ch in 0..self.ch_n {
            self.ch_amp[ch] = amp;
            cmds.push(format!("A {} {:.4}", ch, amp));
        }
        for ic in 0..self.amp_ic_n {
            if let Some(cmd) = self.sync_hard_mute_ic(ic) {
                cmds.push(cmd);
            }
        }
        cmds
    }

    pub fn manual_hard_mute_ic_cmds(&mut self, amp_ic: usize, mute: bool) -> Vec<String> {
        self.amp_ic_hard_mute[amp_ic] = mute;
        vec![format!("H {} {}", amp_ic, if mute { 1 } else { 0 })]
    }

    pub fn manual_hard_mute_all_cmds(&mut self, mute: bool) -> Vec<String> {
        for ic in 0..self.amp_ic_n {
            self.amp_ic_hard_mute[ic] = mute;
        }
        vec![format!("H all {}", if mute { 1 } else { 0 })]
    }

    pub fn ch_soft_mute(&self, ch: usize) -> bool {
        self.ch_soft_mute[ch]
    }

    pub fn ch_amp(&self, ch: usize) -> f32 {
        self.ch_amp[ch]
    }
}
