// 核心数据模型：视频、标记、段落、设置。
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 片段拼接方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConcatMode {
    Direct,
    Fade,
    Crossfade,
    Slide,
    Blank,
}

impl ConcatMode {
    pub fn all() -> &'static [ConcatMode] {
        &[
            ConcatMode::Direct,
            ConcatMode::Fade,
            ConcatMode::Crossfade,
            ConcatMode::Slide,
            ConcatMode::Blank,
        ]
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            ConcatMode::Direct => "直接拼接",
            ConcatMode::Fade => "画面淡入淡出",
            ConcatMode::Crossfade => "交叉淡入",
            ConcatMode::Slide => "加入拼接效果（滑动）",
            ConcatMode::Blank => "加入空白",
        }
    }
    pub fn from_index(i: u32) -> Self {
        ConcatMode::all().get(i as usize).copied().unwrap_or(ConcatMode::Direct)
    }
}

/// 字幕样式：预览与输出共用同一套参数。
/// `#[serde(default)]` 让旧项目文件中缺失的新字段自动取默认值。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleStyle {
    pub font: String,
    pub size: i32,
    /// libass Alignment: 1-9（小键盘布局，1 左下、5 正中、8 上方居中）
    pub alignment: i32,
    /// 距边缘垂直边距（像素）
    pub margin_v: i32,
    /// 主颜色，ASS 格式 &HAABBGGRR
    pub color: String,
    /// 最多显示的行数；超出部分不显示，并在末行加 "..."
    pub max_lines: i32,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        SubtitleStyle {
            font: "Sans".into(),
            size: 26,
            alignment: 2,
            margin_v: 24,
            color: "&H00FFFFFF".into(),
            max_lines: 2,
        }
    }
}

impl SubtitleStyle {
    /// subtitles filter 的 force_style 值。
    pub fn force_style(&self) -> String {
        format!(
            "FontName={},FontSize={},Alignment={},MarginV={},MarginL=16,MarginR=16,PrimaryColour={},OutlineColour=&H00000000,BorderStyle=1,Outline=2,Shadow=1",
            self.font.replace(',', ""), self.size, self.alignment, self.margin_v, self.color
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub concat_mode: ConcatMode,
    pub transition_sec: f64,
    pub blank_sec: f64,
    /// 空白拼接时插入画面颜色，#RRGGBB（仅「加入空白」拼接方式生效）
    pub blank_color: String,
    pub subtitle: SubtitleStyle,
    /// 界面字体族（系统已有字体）
    pub ui_font: String,
    /// 界面字体大小（px）
    pub ui_font_size: i32,
    pub audio_bitrate: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            concat_mode: ConcatMode::Direct,
            transition_sec: 0.5,
            blank_sec: 0.5,
            blank_color: "#000000".into(),
            subtitle: SubtitleStyle::default(),
            ui_font: "Sans".into(),
            ui_font_size: 13,
            audio_bitrate: "160k".into(),
        }
    }
}

/// 已加载视频的信息。
#[derive(Clone, Debug)]
pub struct VideoSource {
    pub path: PathBuf,
    pub duration: f64,
    pub fps: f64,
    pub width: i32,
    pub height: i32,
    pub has_audio: bool,
}

/// 一个段落：两个相邻标记之间（含首尾边界）的时间范围。
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub start: f64,
    pub end: f64,
    pub removed: bool,
}

impl Block {
    #[allow(dead_code)]
    pub fn new(start: f64, end: f64) -> Self {
        Block { start, end, removed: false }
    }
    pub fn duration(&self) -> f64 {
        self.end - self.start
    }
}

/// 编辑器状态。标记始终有序；段落由标记推导，删除状态按时间区间保留。
#[derive(Clone, Debug, Default)]
pub struct Editor {
    pub video: Option<VideoSource>,
    pub cuts: Vec<f64>,
    blocks: Vec<Block>,
    selected: Option<usize>,
}

#[allow(dead_code)]
impl Editor {
    pub fn new() -> Self {
        Editor::default()
    }

    /// 载入视频，自动在时间轴首尾各加一个边界标记。
    pub fn load_video(&mut self, v: VideoSource) {
        self.cuts = vec![0.0, v.duration];
        self.video = Some(v);
        self.selected = None;
        self.refresh_blocks();
    }

    fn duration(&self) -> f64 {
        self.video.as_ref().map(|v| v.duration).unwrap_or(0.0)
    }

    /// 是否为自动生成的首尾边界标记（不可删除）。
    fn is_boundary(&self, t: f64) -> bool {
        let d = self.duration();
        t <= 1e-6 || (d > 0.0 && (t - d).abs() <= 1e-6)
    }

    fn min_gap(&self) -> f64 {
        self.video.as_ref().map(|v| 1.0 / v.fps.max(1.0)).unwrap_or(1.0 / 25.0)
    }

    /// 由标记重新计算段落；按重叠关系继承旧的删除状态。
    pub fn refresh_blocks(&mut self) {
        let dur = match self.video.as_ref() {
            Some(v) => v.duration,
            None => {
                self.blocks.clear();
                return;
            }
        };
        let old = std::mem::take(&mut self.blocks);
        let mut result = Vec::new();
        let mut prev = 0.0f64;
        let mut push = |start: f64, end: f64, old: &Vec<Block>| {
            if end - start < 1e-6 {
                return;
            }
            let mut removed = false;
            if let Some(b) = old.iter().find(|b| b.start < end - 1e-6 && b.end > start + 1e-6) {
                // 仅当旧段落几乎完全落在新段落内时继承删除标记
                if b.start >= start - 1e-3 && b.end <= end + 1e-3 {
                    removed = b.removed;
                }
            }
            result.push(Block { start, end, removed });
        };
        for &c in &self.cuts {
            push(prev, c.min(dur), &old);
            prev = c.min(dur);
        }
        push(prev, dur, &old);
        self.blocks = result;
        if let Some(i) = self.selected {
            if i >= self.blocks.len() {
                self.selected = None;
            }
        }
    }

    /// 在当前位置加标记；返回是否成功。
    pub fn add_cut(&mut self, t: f64) -> bool {
        let dur = match self.video.as_ref() {
            Some(v) => v.duration,
            None => return false,
        };
        if !(t > 0.0 && t < dur) {
            return false;
        }
        let gap = self.min_gap();
        // 帧查看模式下标记落在相邻帧边界，恰好相隔一帧也应允许
        if self.cuts.iter().any(|c| (c - t).abs() < gap - 1e-9) {
            return false;
        }
        self.cuts.push(t);
        self.cuts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        self.refresh_blocks();
        true
    }

    /// 删除距离 t 最近的可删除标记（首尾边界标记保留）。
    pub fn remove_cut_near(&mut self, t: f64) -> bool {
        let mut best = None;
        let mut best_d = f64::MAX;
        for (i, &c) in self.cuts.iter().enumerate() {
            if self.is_boundary(c) {
                continue;
            }
            let d = (c - t).abs();
            if d < best_d {
                best_d = d;
                best = Some(i);
            }
        }
        if let Some(i) = best {
            self.cuts.remove(i);
            self.refresh_blocks();
            true
        } else {
            false
        }
    }

    pub fn remove_last_cut(&mut self) -> bool {
        if let Some(i) = self.cuts.iter().rposition(|&c| !self.is_boundary(c)) {
            self.cuts.remove(i);
            self.refresh_blocks();
            true
        } else {
            false
        }
    }

    /// 清空内部标记，保留首尾边界。
    pub fn clear_cuts(&mut self) {
        self.cuts = vec![0.0, self.duration()];
        self.refresh_blocks();
    }

    /// 内部标记（不含首尾边界），用于保存项目。
    pub fn internal_cuts(&self) -> Vec<f64> {
        let d = self.duration();
        self.cuts.iter().copied()
            .filter(|&t| t > 1e-6 && (d - t).abs() > 1e-6)
            .collect()
    }

    /// 从项目状态恢复标记与删除段落；调用前 video 须已加载。
    pub fn restore(&mut self, cuts: &[f64], removed_ranges: &[(f64, f64)]) {
        let d = self.duration();
        let gap = self.min_gap();
        let mut list = vec![0.0, d];
        for &t in cuts {
            if t > 1e-6 && t < d - 1e-6 && !list.iter().any(|c| (c - t).abs() < gap) {
                list.push(t);
            }
        }
        list.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        self.cuts = list;
        self.selected = None;
        self.blocks.clear();
        self.refresh_blocks();
        for b in self.blocks.iter_mut() {
            if removed_ranges.iter().any(|&(s, e)| {
                (b.start - s).abs() < 1e-3 && (b.end - e).abs() < 1e-3
            }) {
                b.removed = true;
            }
        }
    }

    /// 已删除段落的时间区间，用于保存项目。
    pub fn removed_ranges(&self) -> Vec<(f64, f64)> {
        self.blocks.iter().filter(|b| b.removed).map(|b| (b.start, b.end)).collect()
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn kept_blocks(&self) -> Vec<Block> {
        self.blocks.iter().filter(|b| !b.removed).cloned().collect()
    }

    pub fn toggle_block_removed(&mut self, i: usize) -> bool {
        if let Some(b) = self.blocks.get_mut(i) {
            b.removed = !b.removed;
            true
        } else {
            false
        }
    }

    pub fn select_block(&mut self, i: Option<usize>) {
        self.selected = i;
    }

    pub fn selected_block(&self) -> Option<usize> {
        self.selected
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(dur: f64) -> Editor {
        let mut e = Editor::new();
        e.load_video(VideoSource {
            path: PathBuf::from("v.mp4"),
            duration: dur,
            fps: 25.0,
            width: 640,
            height: 360,
            has_audio: true,
        });
        e
    }

    #[test]
    fn split_blocks() {
        let mut e = editor(10.0);
        assert!(e.add_cut(2.0));
        assert!(e.add_cut(5.0));
        let b = e.blocks();
        assert_eq!(b.len(), 3);
        assert!((b[0].start - 0.0).abs() < 1e-6 && (b[0].end - 2.0).abs() < 1e-6);
        assert!((b[2].start - 5.0).abs() < 1e-6 && (b[2].end - 10.0).abs() < 1e-6);
    }

    #[test]
    fn removed_state_survives_new_cut() {
        let mut e = editor(10.0);
        e.add_cut(5.0);
        e.toggle_block_removed(0);
        e.add_cut(7.0);
        assert!(e.blocks()[0].removed);
        assert!(!e.blocks()[1].removed);
    }

    #[test]
    fn boundary_marks_auto_added_and_protected() {
        let mut e = editor(10.0);
        assert_eq!(e.cuts, vec![0.0, 10.0]);
        // 首尾边界不可通过加标记/删标记/清空改变
        assert!(!e.add_cut(0.0));
        assert!(!e.add_cut(10.0));
        assert!(!e.remove_cut_near(0.0));
        assert!(!e.remove_cut_near(10.0));
        e.add_cut(4.0);
        e.clear_cuts();
        assert_eq!(e.cuts, vec![0.0, 10.0]);
        assert_eq!(e.blocks().len(), 1);
    }

    #[test]
    fn restore_from_project_state() {
        let mut e = editor(10.0);
        assert!(e.add_cut(2.0));
        assert!(e.add_cut(5.0));
        assert!(e.toggle_block_removed(1));
        let cuts = e.internal_cuts();
        let ranges = e.removed_ranges();

        let mut e2 = editor(10.0);
        e2.restore(&cuts, &ranges);
        assert_eq!(e2.cuts, vec![0.0, 2.0, 5.0, 10.0]);
        assert_eq!(e2.blocks().len(), 3);
        assert!(!e2.blocks()[0].removed);
        assert!(e2.blocks()[1].removed);
        assert!(!e2.blocks()[2].removed);
        assert_eq!(e2.internal_cuts(), cuts);
        assert_eq!(e2.removed_ranges(), ranges);
    }

    #[test]
    fn adjacent_frame_cuts_allowed() {
        let mut e = editor(2.0);
        let f = 1.0 / 25.0;
        assert!(e.add_cut(10.0 * f));
        assert!(e.add_cut(11.0 * f), "相邻帧边界也应可加标记");
        assert_eq!(e.blocks().len(), 3);
        // 标记点之后的段落以这一帧为起点
        let b = &e.blocks()[1];
        assert!((b.start - 10.0 * f).abs() < 1e-9);
        assert!((b.end - 11.0 * f).abs() < 1e-9);
    }

    #[test]
    fn settings_defaults_and_old_project_compat() {
        let s = Settings::default();
        assert_eq!(s.subtitle.max_lines, 2, "字幕行数默认 2");
        assert_eq!(s.blank_color, "#000000");
        assert_eq!(s.ui_font_size, 13);
        // 旧项目 JSON 缺少新增字段时，逐字段取默认值
        let old = r#"{"concat_mode":"Direct","transition_sec":0.5,"blank_sec":0.5,
            "subtitle":{"font":"Sans","size":26,"alignment":2,"margin_v":24,"color":"&H00FFFFFF"},
            "audio_bitrate":"160k"}"#;
        let s: Settings = serde_json::from_str(old).expect("旧项目设置应可解析");
        assert_eq!(s.subtitle.max_lines, 2);
        assert_eq!(s.blank_color, "#000000");
        assert_eq!(s.ui_font, "Sans");
        assert_eq!(s.ui_font_size, 13);
    }

    #[test]
    fn remove_near_and_last_keep_boundaries() {
        let mut e = editor(10.0);
        e.add_cut(2.0);
        e.add_cut(5.0);
        assert!(e.remove_cut_near(5.1));
        assert_eq!(e.cuts, vec![0.0, 2.0, 10.0]);
        assert!(e.remove_last_cut());
        assert_eq!(e.cuts, vec![0.0, 10.0]);
        assert!(!e.remove_last_cut());
    }
}
