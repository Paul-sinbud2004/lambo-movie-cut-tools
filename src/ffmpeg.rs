// ffmpeg / ffprobe 封装。
use crate::model::{SubtitleStyle, VideoSource};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn run(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("无法启动 ffmpeg/ffprobe: {}", e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { "ffmpeg 执行失败".into() } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// 探测视频时长、帧率、尺寸和音轨。
pub fn probe(path: &Path) -> Result<VideoSource, String> {
    let meta = run(Command::new("ffprobe")
        .arg("-v").arg("error")
        .arg("-show_entries")
        .arg("format=duration:stream=codec_type,width,height,r_frame_rate,avg_frame_rate,duration")
        .arg("-of").arg("json")
        .arg(path))?;
    let v: Value = serde_json::from_str(&meta).map_err(|e| format!("ffprobe 输出解析失败: {}", e))?;
    let duration = v.get("format").and_then(|f| f.get("duration"))
        .and_then(|d| d.as_str()).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let mut width = 0i32;
    let mut height = 0i32;
    let mut fps = 0.0f64;
    let mut has_audio = false;
    let mut stream_duration = 0.0f64;
    if let Some(streams) = v.get("streams").and_then(|s| s.as_array()) {
        for s in streams {
            match s.get("codec_type").and_then(|c| c.as_str()).unwrap_or("") {
                "video" => {
                    if width == 0 {
                        width = s.get("width").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                        height = s.get("height").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                        stream_duration = s.get("duration").and_then(|x| x.as_str())
                            .and_then(|x| x.parse().ok()).unwrap_or(0.0);
                        for key in ["avg_frame_rate", "r_frame_rate"] {
                            if let Some(r) = s.get(key).and_then(|x| x.as_str()) {
                                let mut it = r.split('/');
                                let a: f64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                                let b: f64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(1.0);
                                if a > 0.0 && b > 0.0 {
                                    fps = a / b;
                                    break;
                                }
                            }
                        }
                    }
                }
                "audio" => has_audio = true,
                _ => {}
            }
        }
    }
    let duration = if duration > 0.0 { duration } else { stream_duration };
    if duration <= 0.0 || width <= 0 || height <= 0 {
        return Err("无法读取视频信息，请确认文件有效".into());
    }
    Ok(VideoSource {
        path: path.to_path_buf(),
        duration,
        fps: if fps > 0.0 { fps } else { 25.0 },
        width,
        height,
        has_audio,
    })
}

/// filtergraph 中的文件路径转义。
fn escape_filter_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\").replace(':', "\\:").replace('\'', "\\'")
}

/// 抽取 t 时刻的单帧；若给了字幕文件则按 style 叠加（预览与输出一致）。
pub fn extract_frame(
    video: &Path,
    t: f64,
    srt: Option<&Path>,
    style: &SubtitleStyle,
    out: &Path,
) -> Result<(), String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-y").arg("-loglevel").arg("error")
        .arg("-ss").arg(format!("{:.6}", t.max(0.0)))
        .arg("-i").arg(video);
    if let Some(s) = srt {
        let vf = format!(
            "subtitles=filename='{}':force_style='{}'",
            escape_filter_path(s),
            style.force_style()
        );
        cmd.arg("-vf").arg(vf);
    }
    cmd.arg("-frames:v").arg("1").arg("-update").arg("1").arg(out);
    run(&mut cmd)?;
    Ok(())
}

