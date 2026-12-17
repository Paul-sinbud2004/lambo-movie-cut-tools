// 项目文件：以 JSON 文本保存本次编辑状态，再次导入后可继续编辑。
use crate::model::Settings;
use crate::output::OutputOptions;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub video_path: Option<PathBuf>,
    pub subtitle_path: Option<PathBuf>,
    /// 内部标记（首尾边界由视频时长推导，不落盘）
    pub cuts: Vec<f64>,
    /// 已标记删除的段落时间区间 [start, end]
    pub removed_ranges: Vec<(f64, f64)>,
    pub current: f64,
    pub frame_step: i32,
    pub time_step: f64,
    pub settings: Settings,
    pub options: Option<OutputOptions>,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            version: VERSION,
            video_path: None,
            subtitle_path: None,
            cuts: Vec::new(),
            removed_ranges: Vec::new(),
            current: 0.0,
            frame_step: 10,
            time_step: 2.5,
            settings: Settings::default(),
            options: None,
        }
    }
}

impl Project {
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("项目序列化失败: {}", e))?;
        std::fs::write(path, text).map_err(|e| format!("保存项目失败: {}", e))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("读取项目失败: {}", e))?;
        let p: Project = serde_json::from_str(&text)
            .map_err(|e| format!("项目格式无效: {}", e))?;
        if p.version > VERSION {
            return Err(format!("项目版本 {} 高于当前支持的 {}", p.version, VERSION));
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_roundtrip() {
        let mut p = Project::default();
        p.video_path = Some(PathBuf::from("/data/a.mp4"));
        p.subtitle_path = Some(PathBuf::from("/data/a.srt"));
        p.cuts = vec![1.5, 4.0, 8.25];
        p.removed_ranges = vec![(4.0, 8.25)];
        p.current = 6.0;
        p.frame_step = 5;
        p.time_step = 2.0;
        p.settings.subtitle.font = "Noto Sans CJK SC".into();
        p.settings.subtitle.size = 32;

        let path = std::env::temp_dir().join("movie_cut_project_test.json");
        p.save(&path).expect("保存失败");
        let q = Project::load(&path).expect("加载失败");
        assert_eq!(q.video_path, p.video_path);
        assert_eq!(q.subtitle_path, p.subtitle_path);
        assert_eq!(q.cuts, p.cuts);
        assert_eq!(q.removed_ranges, p.removed_ranges);
        assert_eq!(q.current, p.current);
        assert_eq!(q.frame_step, 5);
        assert_eq!(q.time_step, 2.0);
        assert_eq!(q.settings.subtitle.font, "Noto Sans CJK SC");
        assert_eq!(q.settings.subtitle.size, 32);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"version\""), "项目文件应为 JSON 文本");
        let _ = std::fs::remove_file(&path);
    }
}
