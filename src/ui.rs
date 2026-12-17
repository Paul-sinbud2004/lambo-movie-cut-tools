// GTK4 界面：静态帧预览、精确时间轴、段落块、设置与输出对话框。
use crate::model::{Block, ConcatMode, Editor, Settings};
use crate::output::{CustomParams, OutputMode, OutputOptions, OutputRequest, Quality};
use crate::subtitles::SubEntry;
use crate::{ffmpeg, output};
use gtk4::prelude::*;
use gtk4::{cairo, glib, Align, Orientation};
use std::sync::mpsc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const CSS: &str = r#"
window { background: #f6f8fb; color: #1f2937; font-family: Sans, "Noto Sans CJK SC"; font-size: 13px; }
.header { background: #eaf0f8; padding: 8px 10px; }
.frame { background: #ffffff; margin: 8px; padding: 10px; }
.preview { background: #111827; }
.marker-line { color: #1d4ed8; }
.section-title { font-weight: bold; color: #334155; }
.btn-primary { background: #2563eb; color: #ffffff; padding: 4px 12px; }
.btn-danger { background: #dc2626; color: #ffffff; padding: 4px 12px; }
.btn-quiet { background: #e5e7eb; color: #1f2937; padding: 4px 12px; }
.block-btn { background: #e3f4e9; color: #14532d; border-radius: 4px; padding: 4px 8px; }
.block-removed { background: #fee2e2; color: #991b1b; text-decoration: line-through; }
.block-selected { outline: 2px solid #2563eb; }
.status { color: #475569; padding: 2px 10px; }
dialog, .dialog { background: #f6f8fb; }
.entry-mono { font-family: monospace; }
.scroll-hint { color: #2563eb; font-weight: bold; padding: 0 3px; }
.scroll-hint.dim { color: #c9d2e0; }
.marker-btn { background: #e5e7eb; color: #1f2937; padding: 4px 10px; min-width: 30px; }
"#;

fn fmt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as i64;
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, ms % 1000)
}
fn fmt_short(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as i64;
    format!("{:02}:{:02}.{:03}", (ms / 60_000) % 60, (ms / 1000) % 60, ms % 1000)
}
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if hi < lo { lo } else if v < lo { lo } else if v > hi { hi } else { v }
}

fn concat_en(c: ConcatMode) -> &'static str {
    match c {
        ConcatMode::Direct => "Direct cut", ConcatMode::Fade => "Fade in/out",
        ConcatMode::Crossfade => "Crossfade", ConcatMode::Slide => "Slide transition",
        ConcatMode::Blank => "Insert blank",
    }
}
fn mode_en(m: OutputMode) -> &'static str {
    match m {
        OutputMode::Embed => "Burn in subtitles", OutputMode::New => "Write new subtitle file",
        OutputMode::Both => "Both", OutputMode::None => "No subtitle handling",
    }
}
fn quality_en(q: Quality) -> &'static str {
    match q {
        Quality::Original => "Original quality", Quality::High => "High quality",
        Quality::Medium => "Normal quality", Quality::Low => "High compression",
        Quality::Streaming => "For streaming", Quality::Mobile => "For mobile",
        Quality::Compact => "Small size",
    }
}

// ---------- 国际化：中文 / 英文 ----------
static LANG_EN: AtomicBool = AtomicBool::new(false);

fn is_en() -> bool { LANG_EN.load(Ordering::Relaxed) }

/// 按当前界面语言取中文或英文文本。
fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if is_en() { en } else { zh }
}

/// 翻译文本不能作 format! 的格式串，用 {} 顺序替换。
fn tf(tpl: &str, args: &[String]) -> String {
    let mut s = tpl.to_string();
    for a in args {
        if let Some(i) = s.find("{}") { s.replace_range(i..i + 2, a); }
    }
    s
}

/// 应用名、版本、作者与仓库地址（About 与发布文件共用）。
pub const APP_NAME_EN: &str = "Lambo Movie Cut Tools";
pub const APP_VERSION: &str = "1.0.2";
pub const APP_EMAIL: &str = "sinbud2004@gmail.com";
pub const APP_URL: &str = "https://github.com/Paul-sinbud2004/lambo-movie-cut-tools";
/// 内嵌应用图标纹理，运行时无需额外资源文件（胶片 + 精确剪切线 + 字幕条）。
fn app_icon_texture() -> Option<gtk4::gdk::Texture> {
    let bytes = gtk4::glib::Bytes::from_static(
        include_bytes!("../resources/lambo-movie-cut-tools.png"));
    gtk4::gdk::Texture::from_bytes(&bytes).ok()
}

fn app_icon() -> Option<gtk4::Image> {
    app_icon_texture().map(|tex| gtk4::Image::from_paintable(Some(&tex)))
}

// ---------- 颜色转换：ASS / 十六进制 / GDK RGBA ----------
fn ass_to_rgba(s: &str) -> gtk4::gdk::RGBA {
    let h = s.trim().trim_start_matches("&H").trim_start_matches("&h");
    let v = if h.len() == 8 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        u32::from_str_radix(h, 16).unwrap_or(0x00FF_FFFF)
    } else {
        0x00FF_FFFF
    };
    gtk4::gdk::RGBA::new(
        (v & 0xFF) as f32 / 255.0,
        ((v >> 8) & 0xFF) as f32 / 255.0,
        ((v >> 16) & 0xFF) as f32 / 255.0,
        1.0,
    )
}

fn rgba_to_ass(c: &gtk4::gdk::RGBA) -> String {
    let (r, g, b) = rgb_u8(c);
    format!("&H00{:02X}{:02X}{:02X}", b, g, r)
}

fn hex_to_rgba(s: &str) -> gtk4::gdk::RGBA {
    let digits = s.trim().trim_start_matches('#');
    let v = if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()) {
        u32::from_str_radix(digits, 16).unwrap_or(0)
    } else {
        0
    };
    gtk4::gdk::RGBA::new(
        ((v >> 16) & 0xFF) as f32 / 255.0,
        ((v >> 8) & 0xFF) as f32 / 255.0,
        (v & 0xFF) as f32 / 255.0,
        1.0,
    )
}

fn rgba_to_hex(c: &gtk4::gdk::RGBA) -> String {
    let (r, g, b) = rgb_u8(c);
    format!("#{:02X}{:02X}{:02X}", r, g, b)
}

fn rgb_u8(c: &gtk4::gdk::RGBA) -> (u32, u32, u32) {
    ((c.red() * 255.0).round() as u32, (c.green() * 255.0).round() as u32, (c.blue() * 255.0).round() as u32)
}

/// 系统已安装的字体族（去重排序），用于界面/字幕字体下拉。
/// 必须用 GTK 控件关联的 PangoContext，独立 new() 的 context 没有 font map。
fn system_fonts(ctx: &gtk4::pango::Context) -> Vec<String> {
    let mut v: Vec<String> = ctx
        .list_families().iter().map(|f| f.name().to_string()).collect();
    v.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    v.dedup();
    v
}

/// 把当前字体名选进下拉；不在系统列表中的字体插到首位以便原样保留。
/// 返回下拉与它实际使用的名称表，便于保存时按索引取回字体名。
fn font_dropdown(fonts: &[String], current: &str) -> (gtk4::DropDown, Vec<String>) {
    let mut names: Vec<String> = fonts.to_vec();
    if !names.iter().any(|n| n == current) {
        names.insert(0, current.to_string());
    }
    let dd = gtk4::DropDown::from_strings(&names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    dd.set_selected(names.iter().position(|n| n == current).unwrap_or(0) as u32);
    dd.set_enable_search(true);
    (dd, names)
}

fn dropdown_text(dd: &gtk4::DropDown, names: &[String], fallback: &str) -> String {
    names.get(dd.selected() as usize).cloned().unwrap_or_else(|| fallback.to_string())
}

#[derive(Clone, Debug)]
struct DrawData {
    duration: f64,
    fps: f64,
    cuts: Vec<f64>,
    blocks: Vec<Block>,
    current: f64,
    view_start: f64,
    px_per_sec: f64,
    frame_view: bool,
    selected: Option<usize>,
}

/// 段带在所有段落调色板中循环取色，保证相邻两段颜色不同。
const SEG_COLORS: &[(f64, f64, f64, f64, f64, f64)] = &[
    (0.68, 0.83, 0.96, 0.20, 0.40, 0.65), // 蓝
    (0.82, 0.91, 0.72, 0.35, 0.52, 0.24), // 绿
    (0.98, 0.85, 0.68, 0.68, 0.45, 0.20), // 橙
    (0.87, 0.80, 0.94, 0.46, 0.32, 0.62), // 紫
    (0.98, 0.80, 0.84, 0.68, 0.28, 0.36), // 粉
    (0.72, 0.89, 0.89, 0.18, 0.48, 0.50), // 青
];

/// 段带在 DrawingArea 中的垂直范围（像素）。
const SEG_TOP: f64 = 18.0;
const SEG_BOTTOM: f64 = 38.0;

/// 帧查看模式：每帧一个窄竖长方条的宽度（像素），也是最大放大倍率。
const FRAME_BAR_W: f64 = 16.0;
const MIN_PPS: f64 = 0.5;

enum Msg {
    Preview { seq: u64, result: Result<PathBuf, String> },
    OutputProgress { pct: f64 },
    OutputFinished(output::OutputResult),
}

struct UiState {
    editor: Editor,
    settings: Settings,
    options: OutputOptions,
    subs: Vec<SubEntry>,
    current: f64,
    view_start: f64,
    px_per_sec: f64,
    seq: u64,
    frame_step: i32,
    time_step: f64,
    frame_view: bool,
    /// 当前项目文件路径：有值时「保存」直接写回该文件
    project_path: Option<PathBuf>,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            editor: Editor::default(),
            settings: Settings::default(),
            options: OutputOptions::default(),
            subs: Vec::new(),
            current: 0.0,
            view_start: 0.0,
            px_per_sec: 0.0,
            seq: 0,
            frame_step: 10,
            time_step: 2.5,
            frame_view: false,
            project_path: None,
        }
    }
}

pub struct App {
    state: RefCell<UiState>,
    dd: Rc<RefCell<DrawData>>,
    sender: mpsc::Sender<Msg>,
    window: gtk4::Window,
    image: gtk4::Picture,
    status: gtk4::Label,
    timeline: gtk4::DrawingArea,
    hscroll: gtk4::Scrollbar,
    scroll_adj: gtk4::Adjustment,
    scroll_sync: Cell<bool>,
    scroll_hint_l: gtk4::Label,
    scroll_hint_r: gtk4::Label,
    markers_box: gtk4::Box,
    markers_scroll: gtk4::ScrolledWindow,
    markers_left: gtk4::Button,
    markers_right: gtk4::Button,
    video_entry: gtk4::Entry,
    sub_entry: gtk4::Entry,
    jump_entry: gtk4::Entry,
    del_block_btn: gtk4::Button,
    b_load_v: gtk4::Button,
    b_load_s: gtk4::Button,
    b_set: gtk4::Button,
    b_out: gtk4::Button,
    b_save: gtk4::Button,
    b_save_as: gtk4::Button,
    b_load_project: gtk4::Button,
    b_prev_frame: gtk4::Button,
    b_next_frame: gtk4::Button,
    b_prev_time: gtk4::Button,
    b_next_time: gtk4::Button,
    frame_spin: gtk4::SpinButton,
    time_spin: gtk4::SpinButton,
    b_jump: gtk4::Button,
    b_pointer: gtk4::Button,
    b_add_cut: gtk4::Button,
    b_del_cut: gtk4::Button,
    b_clear_cut: gtk4::Button,
    b_zoom_out: gtk4::Button,
    b_zoom_in: gtk4::Button,
    b_fit: gtk4::Button,
    b_frame_view: gtk4::Button,
    b_lang: gtk4::Button,
    b_about: gtk4::Button,
    /// 需随语言切换的静态标签：(控件, 中文, 英文)
    labels: RefCell<Vec<(gtk4::Label, &'static str, &'static str)>>,
    progress_dialog: gtk4::Window,
    progress_bar: gtk4::ProgressBar,
    progress_label: gtk4::Label,
    btn_abort: gtk4::Button,
    btn_ok: gtk4::Button,
    controller: RefCell<Option<output::OutputController>>,
    weak_self: RefCell<Option<std::rc::Weak<App>>>,
    /// 动态界面字体 CSS（后注册，覆盖基础 CSS 的字体设置）
    ui_css: gtk4::CssProvider,
    /// 内嵌图标纹理，窗口左上角/任务栏图标共用
    icon_texture: Option<gtk4::gdk::Texture>,
}

impl App {
    pub fn new(app: &gtk4::Application) -> Rc<App> {
        // 未显式设置时按系统 locale 选择，中文环境默认中文
        let loc = std::env::var("LANG").unwrap_or_default().to_lowercase();
        LANG_EN.store(!loc.starts_with("zh"), Ordering::Relaxed);
        let (app_rc, receiver) = {
            let (a, r) = App::create(app);
            (Rc::new(a), r)
        };
        app_rc.weak_self.replace(Some(Rc::downgrade(&app_rc)));
        let a = app_rc.clone();
        app_rc.connect_actions(&a);
        app_rc.apply_lang();
        let a = app_rc.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
            while let Ok(msg) = receiver.try_recv() {
                a.handle_msg(msg);
            }
            glib::ControlFlow::Continue
        });
        app_rc.window.present();
        app_rc
    }

    fn create(application: &gtk4::Application) -> (App, mpsc::Receiver<Msg>) {
        let provider = gtk4::CssProvider::new();
        provider.load_from_data(CSS);
        gtk4::style_context_add_provider_for_display(
            &gtk4::gdk::Display::default().expect("display"),
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let (sender, receiver) = mpsc::channel::<Msg>();
        let ui_css = gtk4::CssProvider::new();
        // 动态字体 provider 优先级高于基础 CSS，修改内容即可实时刷新界面字体
        gtk4::style_context_add_provider_for_display(
            &gtk4::gdk::Display::default().expect("display"),
            &ui_css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );

        let mut app = App {
            state: RefCell::new(UiState::default()),
            dd: Rc::new(RefCell::new(DrawData {
                duration: 0.0, fps: 25.0, cuts: Vec::new(), blocks: Vec::new(),
                current: 0.0, view_start: 0.0, px_per_sec: 0.0, frame_view: false, selected: None,
            })),
            sender,
            window: gtk4::Window::new(),
            image: gtk4::Picture::new(),
            status: gtk4::Label::new(Some(tr("请先加载视频", "Load a video to start"))),
            timeline: gtk4::DrawingArea::new(),
            hscroll: gtk4::Scrollbar::new(Orientation::Horizontal, None::<&gtk4::Adjustment>),
            scroll_adj: gtk4::Adjustment::new(0.0, 0.0, 1.0, 0.1, 1.0, 1.0),
            scroll_sync: Cell::new(false),
            scroll_hint_l: gtk4::Label::new(Some("◀")),
            scroll_hint_r: gtk4::Label::new(Some("▶")),
            markers_box: gtk4::Box::new(Orientation::Horizontal, 4),
            markers_scroll: gtk4::ScrolledWindow::new(),
            markers_left: button("◀", "btn-quiet"),
            markers_right: button("▶", "btn-quiet"),
            video_entry: gtk4::Entry::new(),
            sub_entry: gtk4::Entry::new(),
            jump_entry: gtk4::Entry::new(),
            del_block_btn: gtk4::Button::with_label(tr("删除/恢复选中段", "Toggle Delete Selected")),
            b_load_v: button(tr("加载视频", "Load Video"), "btn-primary"),
            b_load_s: button(tr("加载字幕", "Load Subs"), "btn-quiet"),
            b_set: button(tr("设置", "Settings"), "btn-quiet"),
            b_out: button(tr("输出", "Export"), "btn-primary"),
            b_save: button(tr("保存", "Save"), "btn-quiet"),
            b_save_as: button(tr("另存", "Save As"), "btn-quiet"),
            b_load_project: button(tr("加载", "Load"), "btn-quiet"),
            b_prev_frame: button(tr("◀ 帧", "◀ Frame"), "btn-quiet"),
            b_next_frame: button(tr("帧 ▶", "Frame ▶"), "btn-quiet"),
            b_prev_time: button(tr("◀ 时间", "◀ Time"), "btn-quiet"),
            b_next_time: button(tr("时间 ▶", "Time ▶"), "btn-quiet"),
            frame_spin: spin(1.0, 120.0, 1.0, 10.0, 0),
            time_spin: spin(0.05, 30.0, 0.05, 2.5, 2),
            b_jump: button(tr("跳转", "Go"), "btn-quiet"),
            b_pointer: button(tr("指针", "Playhead"), "btn-quiet"),
            b_add_cut: button(tr("＋ 加标记", "+ Marker"), "btn-primary"),
            b_del_cut: button(tr("删最近标记", "Delete Nearest"), "btn-quiet"),
            b_clear_cut: button(tr("清空标记", "Clear Markers"), "btn-quiet"),
            b_zoom_out: button(tr("缩小", "Zoom Out"), "btn-quiet"),
            b_zoom_in: button(tr("放大", "Zoom In"), "btn-quiet"),
            b_fit: button(tr("适应窗口", "Fit Window"), "btn-quiet"),
            b_frame_view: button(tr("帧查看", "Frame View"), "btn-quiet"),
            b_lang: button(tr("EN", "中"), "btn-quiet"),
            b_about: button(tr("关于", "About"), "btn-quiet"),
            labels: RefCell::new(Vec::new()),
            progress_dialog: gtk4::Window::new(),
            progress_bar: gtk4::ProgressBar::new(),
            progress_label: gtk4::Label::new(Some(tr("准备输出…", "Preparing export…"))),
            btn_abort: button(tr("强制中止", "Abort"), "btn-danger"),
            btn_ok: button(tr("确定", "OK"), "btn-primary"),
            controller: RefCell::new(None),
            weak_self: RefCell::new(None),
            ui_css,
            icon_texture: app_icon_texture(),
        };
        app.window.set_application(Some(application));
        app.build_ui();
        app.apply_ui_font();
        (app, receiver)
    }

    fn build_ui(&mut self) {
        self.window.set_title(Some(tr("蓝博视频编辑器", APP_NAME_EN)));
        let (sw, sh) = screen_size();
        self.window.set_default_size(1240.min((sw - 40).max(900)), 720.min((sh - 60).max(560)));
        self.window.add_css_class("main");
        // 窗口管理器 / 任务栏 / 标题栏左上角统一使用内嵌图标
        if let Some(tex) = self.icon_texture.clone() {
            let w = self.window.clone();
            self.window.connect_realize(move |_| {
                if let Some(surface) = w.surface() {
                    if let Ok(top) = surface.downcast::<gtk4::gdk::Toplevel>() {
                        gtk4::gdk::prelude::ToplevelExt::set_icon_list(&top, &[tex.clone()]);
                    }
                }
            });
        }

        let root = gtk4::Box::new(Orientation::Vertical, 0);
        self.window.set_child(Some(&root));

        // 顶部：文件与全局操作
        let header = gtk4::Box::new(Orientation::Horizontal, 5);
        header.add_css_class("header");
        if let Some(img) = app_icon() {
            img.set_pixel_size(24);
            header.append(&img);
        }
        self.lab(&header, "视频:", "Video:");
        self.video_entry.set_width_chars(22);
        self.video_entry.set_placeholder_text(Some(tr("视频文件路径", "Video file path")));
        header.append(&self.video_entry);
        header.append(&self.b_load_v);
        self.lab(&header, "字幕:", "Subs:");
        self.sub_entry.set_width_chars(18);
        self.sub_entry.set_placeholder_text(Some(tr("SRT / VTT（可选）", "SRT / VTT (optional)")));
        header.append(&self.sub_entry);
        header.append(&self.b_load_s);
        header.append(&self.b_set);
        header.append(&self.b_out);
        header.append(&gtk4::Separator::new(Orientation::Vertical));
        header.append(&self.b_save);
        header.append(&self.b_save_as);
        header.append(&self.b_load_project);
        header.append(&gtk4::Separator::new(Orientation::Vertical));
        header.append(&self.b_lang);
        header.append(&self.b_about);
        root.append(&header);

        // 预览区
        let preview_frame = gtk4::Box::new(Orientation::Vertical, 6);
        preview_frame.add_css_class("frame");
        let title = self.lab(&preview_frame, "静态帧预览（不播放）", "Static Frame Preview (no playback)");
        title.set_xalign(0.0);
        title.add_css_class("section-title");
        self.image.set_hexpand(true);
        self.image.set_vexpand(true);
        self.image.set_content_fit(gtk4::ContentFit::Contain);
        self.image.add_css_class("preview");
        preview_frame.append(&self.image);
        self.status.set_xalign(0.0);
        self.status.add_css_class("status");
        preview_frame.append(&self.status);
        root.append(&preview_frame);

        // 时间轴：上方为跳转/步长一行，下方为绘制区
        let tl_frame = gtk4::Box::new(Orientation::Vertical, 4);
        tl_frame.add_css_class("frame");
        let tl_title = self.lab(&tl_frame, "时间轴（单击定位 / 拖动定位 / 滚轮缩放；彩色段带：单击选中段，悬停看详情）",
            "Timeline (click/drag to seek, scroll to zoom; segment bar: click to select, hover for details)");
        tl_title.set_xalign(0.0);
        tl_title.add_css_class("section-title");

        // 帧/时间跳转与可配置步长合并为一行
        let r_nav = gtk4::Box::new(Orientation::Horizontal, 5);
        r_nav.append(&self.b_prev_frame);
        r_nav.append(&self.b_next_frame);
        r_nav.append(&self.b_prev_time);
        r_nav.append(&self.b_next_time);
        self.lab(&r_nav, "跳转:", "Jump:");
        self.jump_entry.set_width_chars(11);
        self.jump_entry.set_placeholder_text(Some(tr("秒 或 00:01:02.500", "seconds or 00:01:02.500")));
        self.jump_entry.add_css_class("entry-mono");
        r_nav.append(&self.jump_entry);
        r_nav.append(&self.b_jump);
        r_nav.append(&gtk4::Separator::new(Orientation::Vertical));
        self.lab(&r_nav, "帧步长:", "Frame step:");
        r_nav.append(&self.frame_spin);
        self.lab(&r_nav, "时间步长:", "Time step (s):");
        r_nav.append(&self.time_spin);
        r_nav.append(&self.b_pointer);
        tl_frame.append(&r_nav);

        self.timeline.set_content_height(96);
        self.timeline.set_hexpand(true);
        self.timeline.set_has_tooltip(true);
        tl_frame.append(&self.timeline);
        self.hscroll.set_adjustment(Some(&self.scroll_adj));
        self.hscroll.set_hexpand(true);
        let scroll_row = gtk4::Box::new(Orientation::Horizontal, 2);
        self.scroll_hint_l.add_css_class("scroll-hint");
        self.scroll_hint_r.add_css_class("scroll-hint");
        self.scroll_hint_l.set_visible(false);
        self.scroll_hint_r.set_visible(false);
        scroll_row.append(&self.scroll_hint_l);
        scroll_row.append(&self.hscroll);
        scroll_row.append(&self.scroll_hint_r);
        tl_frame.append(&scroll_row);
        root.append(&tl_frame);

        // 标记与段落控制
        let ctrl = gtk4::Box::new(Orientation::Vertical, 5);
        ctrl.add_css_class("frame");
        let r2 = gtk4::Box::new(Orientation::Horizontal, 6);
        r2.append(&self.b_add_cut);
        r2.append(&self.b_del_cut);
        r2.append(&self.b_clear_cut);
        r2.append(&self.del_block_btn);
        self.del_block_btn.add_css_class("btn-danger");
        r2.append(&self.b_zoom_out);
        r2.append(&self.b_zoom_in);
        r2.append(&self.b_fit);
        r2.append(&self.b_frame_view);
        ctrl.append(&r2);

        let r3 = gtk4::Box::new(Orientation::Horizontal, 6);
        self.lab(&r3, "标记:", "Markers:");
        // 标记很多时不再撑宽窗口，改为横向滚动并给出左右可滑动指示
        self.markers_scroll.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::Never);
        self.markers_scroll.set_min_content_width(160);
        self.markers_scroll.set_hexpand(true);
        self.markers_scroll.set_child(Some(&self.markers_box));
        self.markers_left.set_visible(false);
        self.markers_right.set_visible(false);
        r3.append(&self.markers_left);
        r3.append(&self.markers_scroll);
        r3.append(&self.markers_right);
        ctrl.append(&r3);
        root.append(&ctrl);

        let dd = self.dd.clone();
        self.timeline.set_draw_func(move |_, cr, w, h| {
            let d = dd.borrow();
            draw_timeline(&d, cr, w, h);
        });

        // 输出进度会话
        self.progress_dialog.set_title(Some(tr("输出进度", "Export Progress")));
        self.progress_dialog.set_transient_for(Some(&self.window));
        self.progress_dialog.set_modal(true);
        self.progress_dialog.set_default_size(440, 130);
        self.progress_dialog.connect_close_request(|w| {
            w.hide();
            glib::Propagation::Stop
        });
        let pbox = gtk4::Box::new(Orientation::Vertical, 8);
        pbox.add_css_class("frame");
        self.progress_dialog.set_child(Some(&pbox));
        self.progress_label.set_xalign(0.0);
        pbox.append(&self.progress_label);
        self.progress_bar.set_hexpand(true);
        pbox.append(&self.progress_bar);
        let prow = gtk4::Box::new(Orientation::Horizontal, 8);
        prow.set_halign(Align::End);
        prow.append(&self.btn_abort);
        prow.append(&self.btn_ok);
        pbox.append(&prow);
    }

    fn connect_actions(&self, app: &Rc<App>) {
        macro_rules! connect {
            ($btn:expr, $method:ident $(, $arg:expr)?) => {{
                let a = app.clone();
                $btn.connect_clicked(move |_| a.$method($($arg)?));
            }};
        }
        connect!(self.b_load_v, load_video);
        connect!(self.b_load_s, load_subtitle);
        connect!(self.b_set, open_settings);
        connect!(self.b_out, open_output);
        connect!(self.b_save, save_project);
        connect!(self.b_save_as, save_project_as);
        connect!(self.b_load_project, load_project);
        connect!(self.b_prev_frame, step_frame, -1);
        connect!(self.b_next_frame, step_frame, 1);
        connect!(self.b_prev_time, step_time, -1);
        connect!(self.b_next_time, step_time, 1);
        connect!(self.b_jump, jump);
        connect!(self.b_pointer, center_on_pointer);
        connect!(self.b_add_cut, add_cut);
        connect!(self.b_del_cut, del_cut);
        connect!(self.b_clear_cut, clear_cuts);
        connect!(self.b_zoom_out, zoom, 1.0 / 1.3);
        connect!(self.b_zoom_in, zoom, 1.3);
        connect!(self.b_fit, fit_view);
        connect!(self.b_frame_view, frame_view_at_current);
        connect!(self.del_block_btn, del_block);
        connect!(self.b_lang, toggle_lang);
        connect!(self.b_about, open_about);
        connect!(self.markers_left, scroll_markers, -1);
        connect!(self.markers_right, scroll_markers, 1);
        let a = app.clone();
        self.btn_abort.connect_clicked(move |_| a.abort_output());
        let a = app.clone();
        self.btn_ok.connect_clicked(move |_| a.progress_dialog.hide());

        // 跳转步长：改 SpinButton 即写入状态
        let a = app.clone();
        self.frame_spin.connect_value_changed(move |s| a.state.borrow_mut().frame_step = s.value() as i32);
        let a = app.clone();
        self.time_spin.connect_value_changed(move |s| a.state.borrow_mut().time_step = s.value());

        // 段带悬停显示详细信息
        let dd = self.dd.clone();
        self.timeline.connect_query_tooltip(move |w, x, y, _, tip| {
            let d = dd.borrow();
            if let Some(i) = segment_at(&d, x as f64, y as f64, w.width()) {
                let b = &d.blocks[i];
                tip.set_text(Some(&tf(tr(
                    "段{}\n起点 {}  终点 {}\n时长 {} 秒\n{}",
                    "Segment {}\nStart {}  End {}\nDuration {} s\n{}"),
                    &[(i + 1).to_string(), fmt_short(b.start), fmt_short(b.end),
                      format!("{:.3}", b.duration()),
                      if b.removed {
                          tr("状态：已删除（输出时跳过）", "Status: deleted (skipped in export)").to_string()
                      } else {
                          tr("状态：保留", "Status: kept").to_string()
                      }])));
                true
            } else {
                false
            }
        });

        // 时间轴单击与拖动：点在段带上则选中该段，否则定位
        let gesture = gtk4::GestureClick::new();
        let a = app.clone();
        gesture.connect_pressed(move |_, _, x, y| {
            if !a.segment_click(x, y) {
                a.seek_at_x(x);
            }
        });
        self.timeline.add_controller(gesture);

        let drag = gtk4::GestureDrag::new();
        let a = app.clone();
        drag.connect_update(move |g, _| {
            if let (Some((sx, _)), Some((ox, _))) = (g.start_point(), g.offset()) {
                a.seek_at_x(sx + ox);
            }
        });
        self.timeline.add_controller(drag);

        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
        let a = app.clone();
        scroll.connect_scroll(move |_, _, dy| {
            if dy < 0.0 { a.zoom(1.15); } else if dy > 0.0 { a.zoom(1.0 / 1.15); }
            glib::Propagation::Stop
        });
        self.timeline.add_controller(scroll);

        // 水平滚动条：拖动时平移视图起点（不改变当前播放指针）
        let a = app.clone();
        self.scroll_adj.connect_value_changed(move |adj| {
            if a.scroll_sync.get() { return; }
            a.state.borrow_mut().view_start = adj.value();
            a.redraw();
        });
        // 标记栏溢出状态随内容/尺寸变化更新左右指示
        let adj = self.markers_scroll.hadjustment();
        let a = app.clone();
        adj.connect_value_changed(move |_| a.update_markers_hints());
        let a = app.clone();
        adj.connect_notify_local(Some("upper"), move |_, _| a.update_markers_hints());
        let a = app.clone();
        adj.connect_notify_local(Some("page-size"), move |_, _| a.update_markers_hints());
        // 窗口尺寸变化会改变可见时间跨度，重新同步滚动条范围
        let a = app.clone();
        self.timeline.connect_resize(move |_, _, _| a.redraw());

        // 键盘快捷键：Ctrl 组合符合大众习惯，字母/方向键在输入框聚焦时不抢按键
        let key = gtk4::EventControllerKey::new();
        let a = app.clone();
        key.connect_key_pressed(move |_, k, _, mods| {
            use gtk4::gdk::Key as K;
            let ctrl = mods.contains(gtk4::gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gtk4::gdk::ModifierType::SHIFT_MASK);
            let handled = if ctrl {
                match k {
                    K::s | K::S if !shift => { a.save_project(); true }
                    K::s | K::S if shift => { a.save_project_as(); true }
                    K::o | K::O if !shift => { a.load_project(); true }
                    K::o | K::O if shift => { a.load_video(); true }
                    K::e | K::E if !shift => { a.open_output(); true }
                    K::q | K::Q => { a.window.close(); true }
                    K::g | K::G => { a.jump_entry.grab_focus(); true }
                    K::Left => { a.step_time(-1); true }
                    K::Right => { a.step_time(1); true }
                    _ => false,
                }
            } else if a.text_input_focused() {
                false
            } else {
                match k {
                    K::Left => { a.step_frame(-1); true }
                    K::Right => { a.step_frame(1); true }
                    K::Home => { a.seek(0.0); true }
                    K::End => { a.seek_end(); true }
                    K::m | K::M => { a.add_cut(); true }
                    K::n | K::N => { a.del_cut(); true }
                    K::d | K::D => { a.del_block(); true }
                    K::plus | K::equal => { a.zoom(1.3); true }
                    K::minus => { a.zoom(1.0 / 1.3); true }
                    K::f | K::F => { a.fit_view(); true }
                    K::v | K::V => { a.frame_view_at_current(); true }
                    K::i | K::I => { a.center_on_pointer(); true }
                    _ => false,
                }
            };
            if handled { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.window.add_controller(key);
    }

    // 由 App::new 在 channel attach 后调用：这里用一个包装 sender 将消息转发给弱引用
    fn handle_msg(&self, msg: Msg) {
        match msg {
            Msg::Preview { seq, result } => {
                let latest = self.state.borrow().seq;
                if seq != latest { return; }
                match result {
                    Ok(p) => {
                        self.image.set_filename(Some(&p));
                        let t = self.state.borrow().current;
                        self.set_status(&tf(tr("当前时间 {}", "Time {}"), &[fmt_time(t)]));
                    }
                    Err(e) => self.set_status(&tf(tr("预览失败: {}", "Preview failed: {}"), &[e])),
                }
            }
            Msg::OutputProgress { pct } => {
                let pct = pct.max(0.0).min(100.0);
                self.progress_bar.set_fraction(pct / 100.0);
                self.progress_label.set_label(&tf(tr("正在输出… {}%", "Exporting… {}%"), &[format!("{:.0}", pct)]));
            }
            Msg::OutputFinished(res) => {
                self.btn_abort.set_sensitive(false);
                self.btn_ok.set_sensitive(true);
                self.controller.borrow_mut().take();
                match res {
                    output::OutputResult::Done(p) => {
                        self.progress_bar.set_fraction(1.0);
                        self.progress_label.set_label(&tf(tr("输出完成 100%：{}", "Export complete 100%: {}"), &[p.display().to_string()]));
                        self.set_status(&tf(tr("输出完成: {}", "Export complete: {}"), &[p.display().to_string()]));
                    }
                    output::OutputResult::Cancelled => {
                        self.progress_label.set_label(tr("已强制中止，未完成文件已删除", "Aborted; incomplete files removed"));
                        self.set_status(tr("输出已中止", "Export aborted"));
                    }
                    output::OutputResult::Failed(e) => {
                        let first = e.lines().next().unwrap_or(tr("未知错误", "Unknown error"));
                        self.progress_label.set_label(&tf(tr("输出失败：{}", "Export failed: {}"), &[first.to_string()]));
                        self.set_status(&tf(tr("输出失败: {}", "Export failed: {}"), &[e]));
                    }
                }
            }
        }
    }

    fn rc(&self) -> Rc<App> {
        self.weak_self.borrow().as_ref().and_then(|w| w.upgrade()).expect("App RC")
    }

    fn set_status(&self, s: &str) {
        self.status.set_label(s);
    }

    /// 创建可随语言切换的静态标签。
    fn lab(&self, parent: &gtk4::Box, zh: &'static str, en: &'static str) -> gtk4::Label {
        let l = gtk4::Label::new(Some(tr(zh, en)));
        parent.append(&l);
        self.labels.borrow_mut().push((l.clone(), zh, en));
        l
    }

    /// 切换中 / 英界面语言。
    fn toggle_lang(&self) {
        LANG_EN.store(!is_en(), Ordering::Relaxed);
        self.apply_lang();
        self.rebuild_markers_bar();
        self.redraw();
    }

    /// 常驻按钮的 (中文标签, 英文标签, 中文提示, 英文提示)，用于语言切换与快捷键提示。
    fn button_specs(&self) -> Vec<(&gtk4::Button, &'static str, &'static str, &'static str, &'static str)> {
        vec![
            (&self.b_load_v, "加载视频", "Load Video", "选择并加载视频文件  Ctrl+Shift+O", "Choose and load a video file  Ctrl+Shift+O"),
            (&self.b_load_s, "加载字幕", "Load Subs", "加载 SRT/VTT 字幕文件（可选）", "Load an SRT/VTT subtitle file (optional)"),
            (&self.b_set, "设置", "Settings", "设置拼接、转场与字幕样式", "Join mode, transitions and subtitle style"),
            (&self.b_out, "输出", "Export", "设置输出参数并开始导出  Ctrl+E", "Configure and start export  Ctrl+E"),
            (&self.b_save, "保存", "Save", "保存项目到当前文件（无文件时选择路径）  Ctrl+S", "Save project to current file (choose a path if none)  Ctrl+S"),
            (&self.b_save_as, "另存", "Save As", "项目另存为新文件  Ctrl+Shift+S", "Save project as a new file  Ctrl+Shift+S"),
            (&self.b_load_project, "加载", "Load", "打开已保存的项目文件  Ctrl+O", "Open a saved project file  Ctrl+O"),
            (&self.b_prev_frame, "◀ 帧", "◀ Frame", "按所设帧数后退  ←", "Step back by frame step  ←"),
            (&self.b_next_frame, "帧 ▶", "Frame ▶", "按所设帧数前进  →", "Step forward by frame step  →"),
            (&self.b_prev_time, "◀ 时间", "◀ Time", "按所设秒数后退  Ctrl+←", "Step back by time step  Ctrl+←"),
            (&self.b_next_time, "时间 ▶", "Time ▶", "按所设秒数前进  Ctrl+→", "Step forward by time step  Ctrl+→"),
            (&self.b_jump, "跳转", "Go", "跳到输入框中的时间点（Ctrl+G 聚焦输入框）", "Jump to the entered time (Ctrl+G focuses the field)"),
            (&self.b_pointer, "指针", "Playhead", "把时间轴视图移回指针所在位置  I", "Scroll the timeline back to the playhead  I"),
            (&self.b_add_cut, "＋ 加标记", "+ Marker", "在当前位置加标记  M", "Add a marker at current position  M"),
            (&self.b_del_cut, "删最近标记", "Delete Nearest", "删除离当前位置最近的标记  N", "Delete the nearest marker  N"),
            (&self.b_clear_cut, "清空标记", "Clear Markers", "清空所有标记", "Clear all markers"),
            (&self.del_block_btn, "删除/恢复选中段", "Toggle Delete Selected", "删除/恢复选中的段  D", "Toggle delete on selected segment  D"),
            (&self.b_zoom_out, "缩小", "Zoom Out", "缩小时间轴  -", "Zoom out timeline  -"),
            (&self.b_zoom_in, "放大", "Zoom In", "放大时间轴  +", "Zoom in timeline  +"),
            (&self.b_fit, "适应窗口", "Fit Window", "适应窗口  F", "Fit to window  F"),
            (&self.b_frame_view, "帧查看", "Frame View", "以指针为中心进入帧查看  V", "Frame view centered on the playhead  V"),
            (&self.b_lang, "EN", "中", "切换中文 / 英文界面", "Switch between Chinese and English"),
            (&self.b_about, "关于", "About", "关于本软件", "About this application"),
            (&self.btn_abort, "强制中止", "Abort", "强制中止输出", "Abort export"),
            (&self.btn_ok, "确定", "OK", "关闭进度窗口", "Close progress window"),
        ]
    }

    /// 重新设置所有常驻界面文本。
    fn apply_lang(&self) {
        self.window.set_title(Some(tr("蓝博视频编辑器", APP_NAME_EN)));
        self.progress_dialog.set_title(Some(tr("输出进度", "Export Progress")));
        self.b_lang.set_label(tr("EN", "中"));
        self.b_about.set_label(tr("关于", "About"));
        for (b, zh, en, zh_tip, en_tip) in self.button_specs() {
            b.set_label(tr(zh, en));
            b.set_tooltip_text(Some(tr(zh_tip, en_tip)));
        }
        self.markers_left.set_tooltip_text(Some(tr("向左查看更早的标记", "Scroll markers left")));
        self.markers_right.set_tooltip_text(Some(tr("向右查看更晚的标记", "Scroll markers right")));
        for (l, zh, en) in self.labels.borrow().iter() { l.set_label(tr(zh, en)); }
        self.video_entry.set_placeholder_text(Some(tr("视频文件路径", "Video file path")));
        self.sub_entry.set_placeholder_text(Some(tr("SRT / VTT（可选）", "SRT / VTT (optional)")));
        self.jump_entry.set_placeholder_text(Some(tr("秒 或 00:01:02.500", "seconds or 00:01:02.500")));
        let cur = self.status.label().to_string();
        if cur == "请先加载视频" || cur == "Load a video to start" {
            self.status.set_label(tr("请先加载视频", "Load a video to start"));
        }
    }

    /// 应用当前界面字体与字号：重新加载动态 CSS provider 即可刷新全部窗口。
    fn apply_ui_font(&self) {
        let (font, size) = {
            let st = self.state.borrow();
            (st.settings.ui_font.clone(), st.settings.ui_font_size.clamp(8, 32))
        };
        let font = font.replace('"', "").replace('\\', "");
        self.ui_css.load_from_data(&format!(
            "window {{ font-family: \"{}\", Sans, \"Noto Sans CJK SC\"; font-size: {}px; }}",
            font, size));
    }

    /// 关于：软件名、版本、作者邮箱、仓库地址、创作目的。
    fn open_about(&self) {
        let d = gtk4::Window::new();
        d.set_title(Some(tr("关于", "About")));
        d.set_transient_for(Some(&self.window));
        d.set_modal(true);
        d.set_default_size(430, 300);
        let box_ = gtk4::Box::new(Orientation::Vertical, 6);
        box_.add_css_class("frame");
        d.set_child(Some(&box_));

        if let Some(img) = app_icon() {
            img.set_pixel_size(72);
            box_.append(&img);
        }
        let name = gtk4::Label::new(Some(APP_NAME_EN));
        name.add_css_class("section-title");
        box_.append(&name);
        let info = tf(tr("版本 {}\n作者邮箱 {}\n许可协议 MIT", "Version {}\nAuthor email {}\nLicense MIT"),
            &[APP_VERSION.to_string(), APP_EMAIL.to_string()]);
        let l = gtk4::Label::new(Some(&info));
        l.set_xalign(0.0);
        box_.append(&l);
        let link = gtk4::LinkButton::with_label(APP_URL, tr("GitHub 仓库", "GitHub repository"));
        box_.append(&link);
        let about = gtk4::Label::new(Some(tr(
            "为「快速剪一段视频、加上字幕」而生：一个程序只做一件事。",
            "Built for one job: cut a video quickly and add subtitles. One program, one purpose.")));
        about.set_wrap(true);
        about.set_xalign(0.0);
        box_.append(&about);
        let close = gtk4::Button::with_label(tr("关闭", "Close"));
        close.set_halign(Align::End);
        let w = d.clone();
        close.connect_clicked(move |_| w.close());
        box_.append(&close);
        d.present();
    }

    /// 焦点是否在文本输入框内（此时不响应字母/方向快捷键）。
    fn text_input_focused(&self) -> bool {
        gtk4::prelude::GtkWindowExt::focus(&self.window).map(|w| {
            w.is::<gtk4::Entry>() || w.is::<gtk4::SpinButton>()
                || w.is::<gtk4::Text>() || w.is::<gtk4::TextView>()
        }).unwrap_or(false)
    }

    /// 标记栏左右指示按钮：按可见宽度滚动。
    fn scroll_markers(&self, dir: i32) {
        let adj = self.markers_scroll.hadjustment();
        let step = (adj.page_size() * 0.8).max(80.0);
        let max = (adj.upper() - adj.page_size()).max(adj.lower());
        adj.set_value(clamp(adj.value() + dir as f64 * step, adj.lower(), max));
    }

    /// 标记栏溢出时显示左右指示，并按当前位置置灰不可滑动的一侧。
    fn update_markers_hints(&self) {
        let a = self.markers_scroll.hadjustment();
        let (overflow, can_l, can_r) = marker_hint_states(a.lower(), a.upper(), a.page_size(), a.value());
        self.markers_left.set_visible(overflow);
        self.markers_right.set_visible(overflow);
        self.markers_left.set_sensitive(can_l);
        self.markers_right.set_sensitive(can_r);
    }

    fn seek_end(&self) {
        let d = self.state.borrow().editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
        self.seek(d);
    }

    /// 「指针」按钮：拖动时间轴太远后，把视图平移回当前指针（不改变指针位置）。
    fn center_on_pointer(&self) {
        let (cur, d, span) = {
            let st = self.state.borrow();
            let d = st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
            let w = self.timeline.width().max(1) as f64;
            let pps = if st.px_per_sec > 0.0 { st.px_per_sec } else if d > 0.0 { w / d } else { 1.0 };
            (st.current, d, w / pps)
        };
        self.state.borrow_mut().view_start = centered_view_start(cur, span, d);
        self.redraw();
        self.set_status(&tf(tr("视图已回到指针 {}", "View back to playhead {}"), &[fmt_time(cur)]));
    }

    // ---------- 项目保存与加载 ----------
    /// 「保存」：已有项目文件则直接写回，否则走另存流程。
    fn save_project(&self) {
        let existing = self.state.borrow().project_path.clone();
        match existing {
            Some(p) => self.write_project_file(&p),
            None => self.save_project_as(),
        }
    }

    /// 「另存」：总是弹出文件选择器，成功后记为当前项目文件。
    fn save_project_as(&self) {
        if self.state.borrow().editor.video.is_none() {
            self.set_status(tr("请先加载视频，再保存项目", "Load a video before saving a project"));
            return;
        }
        let default_name = {
            let st = self.state.borrow();
            st.editor.video.as_ref().and_then(|v| v.path.file_stem())
                .map(|s| format!("{}.mcb.json", s.to_string_lossy()))
                .unwrap_or_else(|| "project.mcb.json".into())
        };
        let d = gtk4::FileChooserDialog::new(
            Some(tr("另存项目", "Save Project As")), Some(&self.window), gtk4::FileChooserAction::Save,
            &[(tr("取消", "Cancel"), gtk4::ResponseType::Cancel), (tr("保存", "Save"), gtk4::ResponseType::Accept)],
        );
        d.set_current_name(&default_name);
        let a = self.rc();
        d.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Accept {
                if let Some(path) = dlg.file().and_then(|f| f.path()) {
                    a.write_project_file(&path);
                    a.state.borrow_mut().project_path = Some(path);
                }
            }
            dlg.close();
        });
        d.present();
    }

    /// 把当前编辑状态写入指定项目文件。
    fn write_project_file(&self, path: &std::path::Path) {
        let (video_path, sub_path) = {
            let st = self.state.borrow();
            let vp = st.editor.video.as_ref().map(|v| v.path.clone());
            let sp = {
                let s = self.sub_entry.text().to_string();
                if s.trim().is_empty() { None } else { Some(PathBuf::from(s)) }
            };
            (vp, sp)
        };
        if video_path.is_none() {
            self.set_status(tr("请先加载视频，再保存项目", "Load a video before saving a project"));
            return;
        }
        let p = {
            let st = self.state.borrow();
            crate::project::Project {
                version: crate::project::VERSION,
                video_path,
                subtitle_path: sub_path,
                cuts: st.editor.internal_cuts(),
                removed_ranges: st.editor.removed_ranges(),
                current: st.current,
                frame_step: st.frame_step,
                time_step: st.time_step,
                settings: st.settings.clone(),
                options: Some(st.options.clone()),
            }
        };
        match p.save(path) {
            Ok(_) => self.set_status(&tf(tr("已保存项目: {}", "Project saved: {}"), &[path.display().to_string()])),
            Err(e) => self.set_status(&tf(tr("保存项目失败: {}", "Failed to save project: {}"), &[e])),
        }
    }

    fn load_project(&self) {
        let d = gtk4::FileChooserDialog::new(
            Some(tr("加载项目", "Open Project")), Some(&self.window), gtk4::FileChooserAction::Open,
            &[(tr("取消", "Cancel"), gtk4::ResponseType::Cancel), (tr("打开", "Open"), gtk4::ResponseType::Accept)],
        );
        let a = self.rc();
        d.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Accept {
                if let Some(path) = dlg.file().and_then(|f| f.path()) {
                    a.apply_project_file(&path);
                }
            }
            dlg.close();
        });
        d.present();
    }

    /// 读取项目文件并恢复全部编辑状态。
    fn apply_project_file(&self, path: &std::path::Path) {
        let p = match crate::project::Project::load(path) {
            Ok(p) => p,
            Err(e) => { self.set_status(&tf(tr("加载项目失败: {}", "Failed to open project: {}"), &[e])); return; }
        };
        let vp = match p.video_path.as_ref() {
            Some(v) => v.clone(),
            None => { self.set_status(tr("项目未记录视频路径", "Project has no video path")); return; }
        };
        if !vp.exists() {
            self.set_status(&tf(tr("视频文件不存在: {}", "Video file not found: {}"), &[vp.display().to_string()]));
            return;
        }
        let v = match ffmpeg::probe(&vp) {
            Ok(v) => v,
            Err(e) => { self.set_status(&tf(tr("视频加载失败: {}", "Failed to load video: {}"), &[e])); return; }
        };
        {
            let mut st = self.state.borrow_mut();
            st.editor.load_video(v.clone());
            st.editor.restore(&p.cuts, &p.removed_ranges);
            st.current = clamp(p.current, 0.0, v.duration);
            st.view_start = 0.0;
            st.px_per_sec = 0.0;
            st.frame_view = false;
            st.frame_step = p.frame_step;
            st.time_step = p.time_step;
            st.settings = p.settings.clone();
            st.options = p.options.clone().unwrap_or_default();
            st.subs.clear();
        }
        self.video_entry.set_text(&vp.to_string_lossy());
        self.frame_spin.set_value(p.frame_step as f64);
        self.time_spin.set_value(p.time_step);
        self.apply_ui_font();
        self.fit_view();
        self.rebuild_markers_bar();
        self.redraw();
        if let Some(sp) = p.subtitle_path.as_ref() {
            if sp.exists() {
                self.sub_entry.set_text(&sp.to_string_lossy());
                self.do_load_subtitle(sp);
            } else {
                self.sub_entry.set_text("");
                self.set_status(tr("项目字幕文件不存在，已跳过", "Project subtitle file missing, skipped"));
            }
        } else {
            self.sub_entry.set_text("");
        }
        self.refresh_preview();
        self.state.borrow_mut().project_path = Some(path.to_path_buf());
        self.set_status(&tf(tr("已加载项目 {}：标记 {} 个，删除段 {} 个",
            "Project {} loaded: {} markers, {} deleted segments"),
            &[path.file_name().unwrap_or_default().to_string_lossy().to_string(),
              p.cuts.len().to_string(), p.removed_ranges.len().to_string()]));
    }

    // ---------- 文件加载（文件选择器） ----------
    fn load_video(&self) {
        let d = gtk4::FileChooserDialog::new(
            Some(tr("选择视频文件", "Choose Video File")), Some(&self.window), gtk4::FileChooserAction::Open,
            &[(tr("取消", "Cancel"), gtk4::ResponseType::Cancel), (tr("打开", "Open"), gtk4::ResponseType::Accept)],
        );
        let a = self.rc();
        d.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Accept {
                if let Some(path) = dlg.file().and_then(|f| f.path()) {
                    a.video_entry.set_text(&path.to_string_lossy());
                    a.do_load_video(&path);
                }
            }
            dlg.close();
        });
        d.present();
    }

    fn do_load_video(&self, path: &std::path::Path) {
        match ffmpeg::probe(path) {
            Ok(v) => {
                {
                    let mut st = self.state.borrow_mut();
                    st.editor.load_video(v);
                    st.current = 0.0;
                    st.view_start = 0.0;
                    st.px_per_sec = 0.0;
                    st.frame_view = false;
                    st.project_path = None;
                }
                self.fit_view();
                self.rebuild_markers_bar();
                self.refresh_preview();
                self.redraw();
                let st = self.state.borrow();
                let v = st.editor.video.as_ref().unwrap();
                self.set_status(&tf(tr("已加载 {}  时长 {}  帧率 {} fps  {}x{}",
                    "Loaded {}  Duration {}  {} fps  {}x{}"),
                    &[path.file_name().unwrap_or_default().to_string_lossy().to_string(),
                      fmt_time(v.duration), format!("{:.2}", v.fps),
                      v.width.to_string(), v.height.to_string()]));
            }
            Err(e) => self.set_status(&tf(tr("加载失败: {}", "Load failed: {}"), &[e])),
        }
    }

    fn load_subtitle(&self) {
        let d = gtk4::FileChooserDialog::new(
            Some(tr("选择字幕文件（SRT / VTT）", "Choose Subtitle File (SRT / VTT)")), Some(&self.window), gtk4::FileChooserAction::Open,
            &[(tr("取消", "Cancel"), gtk4::ResponseType::Cancel), (tr("打开", "Open"), gtk4::ResponseType::Accept)],
        );
        let a = self.rc();
        d.connect_response(move |dlg, resp| {
            if resp == gtk4::ResponseType::Accept {
                if let Some(path) = dlg.file().and_then(|f| f.path()) {
                    a.sub_entry.set_text(&path.to_string_lossy());
                    a.do_load_subtitle(&path);
                }
            }
            dlg.close();
        });
        d.present();
    }

    fn do_load_subtitle(&self, path: &std::path::Path) {
        match subtitles_load(path) {
            Ok(entries) => {
                let n = entries.len();
                self.state.borrow_mut().subs = entries;
                self.set_status(&tf(tr("已加载字幕 {} 条", "Loaded {} subtitle entries"), &[n.to_string()]));
                self.refresh_preview();
            }
            Err(e) => self.set_status(&tf(tr("字幕加载失败: {}", "Subtitle load failed: {}"), &[e])),
        }
    }

    // ---------- 时间定位 ----------
    fn pps(&self) -> f64 {
        let st = self.state.borrow();
        if st.px_per_sec > 0.0 {
            st.px_per_sec
        } else {
            let d = st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
            let w = self.timeline.width().max(1) as f64;
            if d > 0.0 { w / d } else { 1.0 }
        }
    }

    fn seek(&self, t: f64) {
        // 在借用 state 之前一次性取出所需值，避免 RefCell 重复借用
        let (d, span, fps, frame_view) = {
            let st = self.state.borrow();
            let v = st.editor.video.as_ref();
            let d = v.map(|v| v.duration).unwrap_or(0.0);
            let w = self.timeline.width().max(1) as f64;
            let pps = if st.px_per_sec > 0.0 { st.px_per_sec } else if d > 0.0 { w / d } else { 1.0 };
            (d, w / pps, v.map(|v| v.fps).unwrap_or(25.0).max(1.0), st.frame_view)
        };
        // 帧查看模式下定位对齐到帧起点：点击的这一帧即标记点之后段落的首帧
        let t = if frame_view { frame_start(t, fps).min(d) } else { t };
        let t = clamp(t, 0.0, d);
        {
            let mut st = self.state.borrow_mut();
            st.current = t;
            st.seq = st.seq.wrapping_add(1);
            // 指针移出视图时自动平移
            if t < st.view_start || t > st.view_start + span {
                st.view_start = clamp(t - span / 2.0, 0.0, (d - span).max(0.0));
            }
        }
        self.redraw();
        self.refresh_preview();
    }

    fn seek_at_x(&self, x: f64) {
        let (view_start, pps) = {
            let st = self.state.borrow();
            let d = st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
            let w = self.timeline.width().max(1) as f64;
            let pps = if st.px_per_sec > 0.0 { st.px_per_sec } else if d > 0.0 { w / d } else { 1.0 };
            (st.view_start, pps)
        };
        self.seek(view_start + x / pps);
    }

    fn step_frame(&self, dir: i32) {
        let (fps, cur, step) = {
            let st = self.state.borrow();
            (st.editor.video.as_ref().map(|v| v.fps).unwrap_or(25.0), st.current, st.frame_step)
        };
        self.seek(cur + frame_delta(dir, step, fps));
    }

    fn step_time(&self, dir: i32) {
        let (cur, step) = {
            let st = self.state.borrow();
            (st.current, st.time_step)
        };
        self.seek(cur + time_delta(dir, step));
    }

    /// 点击段带则选中对应段落，返回是否命中段带。
    fn segment_click(&self, x: f64, y: f64) -> bool {
        let idx = {
            let d = self.dd.borrow();
            segment_at(&d, x, y, self.timeline.width())
        };
        match idx {
            Some(i) => {
                self.state.borrow_mut().editor.select_block(Some(i));
                self.redraw();
                self.set_status(&tf(tr("已选中段{}（用“删除/恢复选中段”切换删除状态）",
                    "Segment {} selected (use Toggle Delete Selected)"), &[(i + 1).to_string()]));
                true
            }
            None => false,
        }
    }

    fn jump(&self) {
        let s = self.jump_entry.text().to_string();
        let t = parse_jump(&s).or_else(|| s.trim().parse::<f64>().ok());
        match t {
            Some(t) => self.seek(t),
            None => self.set_status(tr("时间格式无效，请输入秒或 00:01:02.500", "Invalid time; use seconds or 00:01:02.500")),
        }
    }

    // ---------- 标记与段落 ----------
    fn add_cut(&self) {
        let t = self.state.borrow().current;
        let ok = self.state.borrow_mut().editor.add_cut(t);
        if ok {
            self.rebuild_markers_bar();
            self.redraw();
            self.set_status(&tf(tr("已在 {} 加标记", "Marker added at {}"), &[fmt_time(t)]));
        } else {
            self.set_status(tr("此处不能加标记（过近或超出范围）", "Cannot add a marker here (too close or out of range)"));
        }
    }

    fn del_cut(&self) {
        let t = self.state.borrow().current;
        if self.state.borrow_mut().editor.remove_cut_near(t) {
            self.rebuild_markers_bar();
            self.redraw();
        }
    }

    fn clear_cuts(&self) {
        self.state.borrow_mut().editor.clear_cuts();
        self.rebuild_markers_bar();
        self.redraw();
    }

    fn del_block(&self) {
        let idx = self.state.borrow().editor.selected_block();
        match idx {
            Some(i) => {
                self.state.borrow_mut().editor.toggle_block_removed(i);
                    self.redraw();
            }
            None => self.set_status(tr("请先单击时间轴上的彩色段带选中段落", "Click a colored segment on the timeline first")),
        }
    }

    /// 标记栏：首尾显示「起/终」，内部标记只显示序号；悬停看时间点，单击跳到该标记。
    fn rebuild_markers_bar(&self) {
        while let Some(c) = self.markers_box.first_child() {
            self.markers_box.remove(&c);
        }
        let (cuts, dur) = {
            let st = self.state.borrow();
            (st.editor.cuts.clone(), st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0))
        };
        let labels = marker_labels(&cuts, dur);
        for (ct, label) in cuts.iter().zip(labels.iter()) {
            let tip = if label == tr("起", "Start") {
                tf(tr("起点 {}（单击跳到此处）", "Start {} (click to seek)"), &[fmt_time(*ct)])
            } else if label == tr("终", "End") {
                tf(tr("终点 {}（单击跳到此处）", "End {} (click to seek)"), &[fmt_time(*ct)])
            } else {
                tf(tr("标记 {}：{}（单击跳到此处）", "Marker {}: {} (click to seek)"),
                    &[label.clone(), fmt_time(*ct)])
            };
            let btn = gtk4::Button::with_label(label);
            btn.add_css_class("marker-btn");
            btn.set_tooltip_text(Some(&tip));
            let a = self.rc();
            let tt = *ct;
            btn.connect_clicked(move |_| a.seek(tt));
            self.markers_box.append(&btn);
        }
        self.update_markers_hints();
    }

    // ---------- 视图缩放 ----------
    fn max_pps(&self) -> f64 {
        let fps = self.state.borrow().editor.video.as_ref().map(|v| v.fps).unwrap_or(25.0);
        max_pps(fps)
    }

    fn zoom(&self, factor: f64) {
        let (anchor, in_frame) = {
            let st = self.state.borrow();
            (st.current, st.frame_view)
        };
        let max = self.max_pps();
        let old_pps = self.pps();
        let (new_pps, frame_view) = zoom_target(old_pps, factor, max, in_frame);
        if frame_view && !in_frame {
            // 放大到最大后继续放大 → 进入帧查看模式
            self.enter_frame_view(anchor);
            return;
        }
        if frame_view == in_frame && (new_pps - old_pps).abs() < 1e-9 { return; }
        self.apply_zoom(anchor, old_pps, new_pps, frame_view);
    }

    fn apply_zoom(&self, anchor: f64, old_pps: f64, new_pps: f64, frame_view: bool) {
        {
            let mut st = self.state.borrow_mut();
            st.px_per_sec = new_pps;
            st.frame_view = frame_view;
            let span = self.timeline.width().max(1) as f64 / new_pps;
            let d = st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
            st.view_start = clamp(anchor - (anchor - st.view_start) * old_pps / new_pps, 0.0, (d - span).max(0.0));
        }
        self.redraw();
    }

    /// 进入帧查看模式：每帧一个窄竖长方条，指针居中并对齐帧起点。
    fn enter_frame_view(&self, center: f64) {
        let mut st = self.state.borrow_mut();
        let (d, fps) = match st.editor.video.as_ref() {
            Some(v) => (v.duration, v.fps.max(1.0)),
            None => { drop(st); self.set_status(tr("请先加载视频", "Please load a video first")); return; }
        };
        let pps = max_pps(fps);
        let span = self.timeline.width().max(1) as f64 / pps;
        let t = clamp(frame_start(center, fps), 0.0, d);
        st.frame_view = true;
        st.px_per_sec = pps;
        st.current = t;
        st.view_start = clamp(t - span / 2.0, 0.0, (d - span).max(0.0));
        st.seq = st.seq.wrapping_add(1);
        drop(st);
        self.redraw();
        self.refresh_preview();
    }

    /// “帧查看”按钮：放大指针所在位置到帧查看模式。
    fn frame_view_at_current(&self) {
        let cur = self.state.borrow().current;
        self.enter_frame_view(cur);
    }

    fn fit_view(&self) {
        let d = self.state.borrow().editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
        {
            let mut st = self.state.borrow_mut();
            st.px_per_sec = 0.0;
            st.view_start = 0.0;
            st.frame_view = false;
        }
        let _ = d;
        self.redraw();
    }

    fn redraw(&self) {
        let st = self.state.borrow();
        let d = DrawData {
            duration: st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0),
            fps: st.editor.video.as_ref().map(|v| v.fps).unwrap_or(25.0).max(1.0),
            cuts: st.editor.cuts.clone(),
            blocks: st.editor.blocks().to_vec(),
            current: st.current,
            view_start: st.view_start,
            frame_view: st.frame_view,
            selected: st.editor.selected_block(),
            px_per_sec: if st.px_per_sec > 0.0 { st.px_per_sec } else {
                let w = self.timeline.width().max(1) as f64;
                let dur = st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
                if dur > 0.0 { w / dur } else { 1.0 }
            },
        };
        drop(st);
        *self.dd.borrow_mut() = d;
        self.timeline.queue_draw();
        self.sync_scrollbar();
    }

    /// 将视图起点/可见跨度同步到水平滚动条（仅在视图超出窗口时可用）。
    fn sync_scrollbar(&self) {
        let (duration, pps, view_start, width) = {
            let st = self.state.borrow();
            let d = st.editor.video.as_ref().map(|v| v.duration).unwrap_or(0.0);
            let w = self.timeline.width().max(1) as f64;
            let pps = if st.px_per_sec > 0.0 { st.px_per_sec } else if d > 0.0 { w / d } else { 1.0 };
            (d, pps, st.view_start, w)
        };
        let (upper, page_size, value, need) = scroll_params(duration, width, pps, view_start);
        self.scroll_sync.set(true);
        self.scroll_adj.set_lower(0.0);
        self.scroll_adj.set_upper(upper);
        self.scroll_adj.set_page_size(page_size);
        self.scroll_adj.set_step_increment((page_size * 0.1).max(0.01));
        self.scroll_adj.set_page_increment((page_size * 0.9).max(0.1));
        self.scroll_adj.set_value(value);
        self.scroll_sync.set(false);
        self.hscroll.set_sensitive(need);
        self.scroll_hint_l.set_visible(need);
        self.scroll_hint_r.set_visible(need);
        set_hint(&self.scroll_hint_l, !need || value <= 0.001);
        set_hint(&self.scroll_hint_r, !need || value >= upper - page_size - 0.001);
    }

    // ---------- 预览 ----------
    fn refresh_preview(&self) {
        let (video, subs, settings, seq) = {
            let st = self.state.borrow();
            (st.editor.video.clone(), st.subs.clone(), st.settings.clone(), st.seq)
        };
        let Some(v) = video else { return };
        let t = self.state.borrow().current;
        let out = std::env::temp_dir().join(format!("movie_cut_preview_{}.png", seq));
        let srt = {
            let mut entries = crate::subtitles::shift_for_preview(&subs, t);
            crate::subtitles::apply_line_limit(&mut entries, settings.subtitle.max_lines);
            if entries.is_empty() {
                None
            } else {
                let p = std::env::temp_dir().join(format!("movie_cut_preview_{}.srt", seq));
                match crate::subtitles::write_srt(&p, &entries) {
                    Ok(_) => Some(p),
                    Err(_) => None,
                }
            }
        };
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = ffmpeg::extract_frame(&v.path, t, srt.as_deref(), &settings.subtitle, &out);
            let _ = sender.send(Msg::Preview { seq, result: result.map(|_| out) });
        });
    }

    // ---------- 设置对话框 ----------
    fn open_settings(&self) {
        let dialog = gtk4::Window::new();
        dialog.set_title(Some(tr("设置", "Settings")));
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.set_default_size(500, 560);
        let outer = gtk4::Box::new(Orientation::Vertical, 0);
        dialog.set_child(Some(&outer));
        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroller.set_vexpand(true);
        outer.append(&scroller);
        let box_ = gtk4::Box::new(Orientation::Vertical, 8);
        box_.add_css_class("frame");
        scroller.set_child(Some(&box_));

        let st = self.state.borrow().settings.clone();
        let fonts = system_fonts(&self.window.pango_context());

        let concat = gtk4::DropDown::from_strings(
            &ConcatMode::all().iter().map(|c| tr(c.as_str(), concat_en(*c))).collect::<Vec<_>>());
        concat.set_selected(st.concat_mode as u32);
        row(&box_, tr("拼接方式", "Join mode"), &concat);
        // 空白拼接颜色紧跟拼接方式，仅在「加入空白」时生效
        let blank_color = gtk4::ColorDialogButton::new(Some(gtk4::ColorDialog::new()));
        blank_color.set_rgba(&hex_to_rgba(&st.blank_color));
        blank_color.set_tooltip_text(Some(tr("仅「加入空白」拼接方式生效", "Only applies to the Insert blank join mode")));
        row(&box_, tr("空白拼接颜色", "Blank color"), &blank_color);
        let trans = spin(0.1, 3.0, 0.1, 0.1, 1);
        trans.set_value(st.transition_sec.clamp(0.1, 3.0));
        row(&box_, tr("转场时长(秒)", "Transition (s)"), &trans);
        let blank = spin(0.0, 3.0, 0.1, 0.1, 1);
        blank.set_value(st.blank_sec.clamp(0.0, 3.0));
        row(&box_, tr("空白时长(秒)", "Blank (s)"), &blank);

        let (sub_font, sub_fonts) = font_dropdown(&fonts, &st.subtitle.font);
        row(&box_, tr("字幕字体", "Subtitle font"), &sub_font);
        let size = spin(8.0, 96.0, 1.0, 1.0, 1);
        size.set_value(st.subtitle.size as f64);
        row(&box_, tr("字幕大小", "Subtitle size"), &size);
        let sub_color = gtk4::ColorDialogButton::new(Some(gtk4::ColorDialog::new()));
        sub_color.set_rgba(&ass_to_rgba(&st.subtitle.color));
        row(&box_, tr("字幕颜色", "Subtitle color"), &sub_color);
        let pos = gtk4::DropDown::from_strings(&[
            tr("下方居中", "Bottom center"), tr("左下方", "Bottom left"), tr("右下方", "Bottom right"),
            tr("上方居中", "Top center"), tr("正中", "Center"), tr("左上方", "Top left"), tr("右上方", "Top right"),
        ]);
        let alignments = [2, 1, 3, 8, 5, 7, 9];
        let idx = alignments.iter().position(|a| *a == st.subtitle.alignment).unwrap_or(0) as u32;
        pos.set_selected(idx);
        row(&box_, tr("字幕位置", "Subtitle position"), &pos);
        let margin = spin(0.0, 200.0, 2.0, 2.0, 1);
        margin.set_value(st.subtitle.margin_v as f64);
        row(&box_, tr("字幕边距", "Subtitle margin"), &margin);
        let lines = spin(1.0, 10.0, 1.0, 1.0, 0);
        lines.set_value(st.subtitle.max_lines.clamp(1, 10) as f64);
        lines.set_tooltip_text(Some(tr("超出的行不显示，末行加 ...", "Extra lines are hidden with ... appended")));
        row(&box_, tr("字幕最多行数", "Max subtitle lines"), &lines);

        let (ui_font, ui_fonts) = font_dropdown(&fonts, &st.ui_font);
        row(&box_, tr("界面字体", "UI font"), &ui_font);
        let ui_size = spin(8.0, 32.0, 1.0, 1.0, 0);
        ui_size.set_value(st.ui_font_size.clamp(8, 32) as f64);
        row(&box_, tr("界面字体大小", "UI font size"), &ui_size);
        let audio = gtk4::DropDown::from_strings(&["96k", "128k", "160k", "192k", "256k"]);
        let rates = ["96k", "128k", "160k", "192k", "256k"];
        audio.set_selected(rates.iter().position(|r| *r == st.audio_bitrate).unwrap_or(2) as u32);
        row(&box_, tr("音频码率", "Audio bitrate"), &audio);

        let buttons = gtk4::Box::new(Orientation::Horizontal, 8);
        buttons.set_halign(Align::End);
        buttons.set_margin_start(8);
        buttons.set_margin_end(8);
        buttons.set_margin_bottom(8);
        let cancel = gtk4::Button::with_label(tr("取消", "Cancel"));
        let save = gtk4::Button::with_label(tr("保存", "Save"));
        save.add_css_class("btn-primary");
        buttons.append(&cancel);
        buttons.append(&save);
        outer.append(&buttons);

        let w = dialog.clone();
        cancel.connect_clicked(move |_| w.close());
        let w = dialog.clone();
        let a = self.rc();
        save.connect_clicked(move |_| {
            let mut s = a.state.borrow_mut().settings.clone();
            s.concat_mode = ConcatMode::from_index(concat.selected());
            s.blank_color = rgba_to_hex(&blank_color.rgba());
            s.transition_sec = trans.value();
            s.blank_sec = blank.value();
            s.subtitle.font = dropdown_text(&sub_font, &sub_fonts, &st.subtitle.font);
            s.subtitle.size = size.value() as i32;
            s.subtitle.color = rgba_to_ass(&sub_color.rgba());
            s.subtitle.alignment = alignments[pos.selected() as usize];
            s.subtitle.margin_v = margin.value() as i32;
            s.subtitle.max_lines = lines.value() as i32;
            s.ui_font = dropdown_text(&ui_font, &ui_fonts, &st.ui_font);
            s.ui_font_size = ui_size.value() as i32;
            s.audio_bitrate = rates[audio.selected() as usize].to_string();
            a.state.borrow_mut().settings = s;
            a.apply_ui_font();
            a.set_status(tr("设置已保存", "Settings saved"));
            a.refresh_preview();
            w.close();
        });
        dialog.present();
    }

    // ---------- 输出进度会话 ----------
    fn start_output(&self, req: OutputRequest) {
        self.progress_bar.set_fraction(0.0);
        self.progress_label.set_label(tr("正在输出… 0%", "Exporting… 0%"));
        self.btn_abort.set_sensitive(true);
        self.btn_ok.set_sensitive(false);
        let controller = output::OutputController::new();
        self.controller.borrow_mut().replace(controller.clone());
        self.progress_dialog.present();

        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let on_progress = |pct: f64| {
                let _ = sender.send(Msg::OutputProgress { pct });
            };
            let res = output::run_output_with_progress(req, on_progress, &controller);
            let _ = sender.send(Msg::OutputFinished(res));
        });
    }

    fn abort_output(&self) {
        let controller = self.controller.borrow().clone();
        if let Some(c) = controller {
            c.cancel();
            self.progress_label.set_label(tr("正在中止… 正在删除未完成文件", "Aborting… removing incomplete files"));
            self.btn_abort.set_sensitive(false);
        }
    }

    // ---------- 输出对话框 ----------
    fn open_output(&self) {
        if self.state.borrow().editor.video.is_none() {
            self.set_status(tr("请先加载视频", "Please load a video first"));
            return;
        }
        let dialog = gtk4::Window::new();
        dialog.set_title(Some(tr("输出设置", "Export Settings")));
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.set_default_size(520, 520);
        let box_ = gtk4::Box::new(Orientation::Vertical, 8);
        box_.add_css_class("frame");
        dialog.set_child(Some(&box_));

        let mut o = self.state.borrow().options.clone();
        // 合理默认：输出目录取视频所在目录，避免每次手动选择
        if o.out_dir == PathBuf::from(".") {
            if let Some(v) = self.state.borrow().editor.video.as_ref() {
                if let Some(parent) = v.path.parent() {
                    if !parent.as_os_str().is_empty() {
                        o.out_dir = parent.to_path_buf();
                    }
                }
            }
        }
        let mode = gtk4::DropDown::from_strings(&[
            tr(OutputMode::Embed.as_str(), mode_en(OutputMode::Embed)),
            tr(OutputMode::New.as_str(), mode_en(OutputMode::New)),
            tr(OutputMode::Both.as_str(), mode_en(OutputMode::Both)),
            tr(OutputMode::None.as_str(), mode_en(OutputMode::None)),
        ]);
        mode.set_selected(match o.mode { OutputMode::Embed => 0, OutputMode::New => 1, OutputMode::Both => 2, OutputMode::None => 3 });
        row(&box_, tr("字幕处理", "Subtitle handling"), &mode);
        let quality = gtk4::DropDown::from_strings(
            &Quality::all().iter().map(|q| tr(q.as_str(), quality_en(*q))).collect::<Vec<_>>());
        quality.set_selected(Quality::all().iter().position(|q| *q == o.quality).unwrap_or(0) as u32);
        row(&box_, tr("质量模板", "Quality preset"), &quality);

        let custom_chk = gtk4::CheckButton::with_label(tr("使用自定义参数（勾选后忽略质量模板）",
            "Use custom parameters (overrides quality preset)"));
        custom_chk.set_active(o.custom.enabled);
        box_.append(&custom_chk);
        let cbox = gtk4::Box::new(Orientation::Vertical, 6);
        cbox.set_sensitive(o.custom.enabled);
        let vcodec = gtk4::Entry::new(); vcodec.set_text(&o.custom.vcodec);
        let crf = gtk4::Entry::new(); crf.set_text(&o.custom.crf);
        let preset = gtk4::Entry::new(); preset.set_text(&o.custom.preset);
        let ab = gtk4::Entry::new(); ab.set_text(&o.custom.audio_bitrate);
        let mh = spin(0.0, 2160.0, 10.0, 10.0, 1); mh.set_value(o.custom.max_height as f64);
        let extra = gtk4::Entry::new(); extra.set_text(&o.custom.extra);
        extra.set_placeholder_text(Some(tr("附加 ffmpeg 参数", "Extra ffmpeg options")));
        row(&cbox, tr("视频编码", "Video codec"), &vcodec);
        row(&cbox, tr("CRF", "CRF"), &crf);
        row(&cbox, tr("预设", "Preset"), &preset);
        row(&cbox, tr("音频码率", "Audio bitrate"), &ab);
        row(&cbox, tr("最大高度(0=原尺寸)", "Max height (0=original)"), &mh);
        row(&cbox, tr("附加参数", "Extra options"), &extra);
        box_.append(&cbox);
        let cbox_weak = cbox.clone();
        custom_chk.connect_toggled(move |b| cbox_weak.set_sensitive(b.is_active()));

        let dir_btn = gtk4::Button::with_label(&tf(tr("目录: {}", "Dir: {}"), &[o.out_dir.display().to_string()]));
        let dir_label = dir_btn.clone();
        let w = dialog.clone();
        dir_btn.connect_clicked(move |_| {
            let d = gtk4::FileChooserDialog::new(
                Some(tr("选择输出目录", "Choose Output Folder")), Some(&w), gtk4::FileChooserAction::SelectFolder,
                &[(tr("取消", "Cancel"), gtk4::ResponseType::Cancel), (tr("选择", "Select"), gtk4::ResponseType::Accept)],
            );
            let lbl = dir_label.clone();
            d.connect_response(move |dlg, resp| {
                if resp == gtk4::ResponseType::Accept {
                    if let Some(p) = dlg.current_folder() {
                        if let Some(path) = p.path() {
                            lbl.set_label(&tf(tr("目录: {}", "Dir: {}"), &[path.display().to_string()]));
                        }
                    }
                }
                dlg.close();
            });
            d.present();
        });
        box_.append(&dir_btn);
        let name = gtk4::Entry::new();
        name.set_text(&o.filename);
        name.set_placeholder_text(Some(tr("留空则使用 视频名_cut.mp4", "Leave empty for <video>_cut.mp4")));
        row(&box_, tr("文件名", "Filename"), &name);

        let buttons = gtk4::Box::new(Orientation::Horizontal, 8);
        buttons.set_halign(Align::End);
        let cancel = gtk4::Button::with_label(tr("取消", "Cancel"));
        let start = gtk4::Button::with_label(tr("开始输出", "Start Export"));
        start.add_css_class("btn-primary");
        buttons.append(&cancel);
        buttons.append(&start);
        box_.append(&buttons);

        let w = dialog.clone();
        cancel.connect_clicked(move |_| w.close());
        let w = dialog.clone();
        let a = self.rc();
        start.connect_clicked(move |_| {
            let mut opt = OutputOptions {
                mode: OutputMode::from_index(mode.selected()),
                quality: Quality::from_index(quality.selected()),
                custom: CustomParams {
                    enabled: custom_chk.is_active(),
                    vcodec: vcodec.text().to_string(),
                    crf: crf.text().to_string(),
                    preset: preset.text().to_string(),
                    audio_bitrate: ab.text().to_string(),
                    max_height: mh.value() as i32,
                    extra: extra.text().to_string(),
                },
                out_dir: PathBuf::from(dir_btn.label().unwrap_or_default().as_str().trim_start_matches(tr("目录: ", "Dir: "))),
                filename: name.text().to_string(),
            };
            if opt.out_dir.as_os_str().is_empty() { opt.out_dir = PathBuf::from("."); }
            a.state.borrow_mut().options = opt.clone();
            if let Err(e) = std::fs::create_dir_all(&opt.out_dir) {
                a.set_status(&tf(tr("无法创建输出目录: {}", "Cannot create output directory: {}"), &[e.to_string()]));
                return;
            }
            let st = a.state.borrow();
            let Some(v) = st.editor.video.clone() else { return };
            let req = OutputRequest {
                video: v,
                blocks: st.editor.kept_blocks(),
                subs: st.subs.clone(),
                settings: st.settings.clone(),
                options: opt,
            };
            drop(st);
            a.set_status(&tf(tr("开始输出：片段 {} 个，预计 {} 秒", "Exporting: {} clips, about {} s"),
                &[req.blocks.len().to_string(), (output::output_duration(&req) as i64).to_string()]));
            a.start_output(req);
            w.close();
        });
        dialog.present();
    }
}

/// 屏幕几何尺寸，用于把窗口默认大小收敛在屏幕内。
fn screen_size() -> (i32, i32) {
    let display = match gtk4::gdk::Display::default() { Some(d) => d, None => return (1366, 768) };
    let monitor = display.monitors().item(0).and_then(|o| o.downcast::<gtk4::gdk::Monitor>().ok());
    match monitor {
        Some(m) => { let g = m.geometry(); (g.width().max(800), g.height().max(600)) }
        None => (1366, 768),
    }
}

/// 「指针」按钮的视图起点：让指针落在视图中央并钳制在可滚动范围内。
fn centered_view_start(current: f64, span: f64, duration: f64) -> f64 {
    clamp(current - span / 2.0, 0.0, (duration - span).max(0.0))
}

/// 标记栏按钮文本：首尾为「起/终」，内部标记按序编号。纯函数便于单测。
fn marker_labels(cuts: &[f64], dur: f64) -> Vec<String> {
    let mut out = Vec::new();
    let mut n = 0usize;
    for ct in cuts {
        if *ct <= 1e-6 {
            out.push(tr("起", "Start").to_string());
        } else if dur > 0.0 && (*ct - dur).abs() <= 1e-6 {
            out.push(tr("终", "End").to_string());
        } else {
            n += 1;
            out.push(n.to_string());
        }
    }
    out
}

/// 标记栏指示状态：(是否溢出, 可向左滑, 可向右滑)。纯函数便于单测。
fn marker_hint_states(lower: f64, upper: f64, page_size: f64, value: f64) -> (bool, bool, bool) {
    let max = (upper - page_size).max(lower);
    let overflow = upper - page_size > 1.0;
    (overflow, overflow && value > lower + 1.0, overflow && value < max - 1.0)
}

/// 切换可滑动指示的可用/置灰状态。
fn set_hint(label: &gtk4::Label, dim: bool) {
    if dim { label.add_css_class("dim"); } else { label.remove_css_class("dim"); }
}

fn frame_delta(dir: i32, step: i32, fps: f64) -> f64 {
    let n = if step <= 0 { 1 } else { step };
    dir as f64 * n as f64 / fps.max(1.0)
}

fn time_delta(dir: i32, step: f64) -> f64 {
    dir as f64 * step
}

/// 最大放大倍率：每帧占 FRAME_BAR_W 像素；再继续放大即进入帧查看模式。
fn max_pps(fps: f64) -> f64 {
    fps.max(1.0) * FRAME_BAR_W
}

/// 时间对齐到所在帧的起点。
fn frame_start(t: f64, fps: f64) -> f64 {
    ((t * fps.max(1.0) + 1e-6).floor()) / fps.max(1.0)
}

/// 缩放目标：返回 (新 pps, 是否处于/进入帧查看模式)。
fn zoom_target(old_pps: f64, factor: f64, max: f64, in_frame: bool) -> (f64, bool) {
    if in_frame {
        // 帧查看已是最大；继续放大无效，缩小则退出帧查看从最大倍率继续缩
        if factor > 1.0 { return (max, true); }
        return (clamp(max * factor, MIN_PPS, max), false);
    }
    if factor > 1.0 && old_pps >= max - 1e-6 { return (max, true); }
    (clamp(old_pps * factor, MIN_PPS, max), false)
}

/// 滚动条参数：返回 (upper, page_size=可见跨度, value=视图起点, 是否需要滚动条)。
fn scroll_params(duration: f64, width: f64, pps: f64, view_start: f64) -> (f64, f64, f64, bool) {
    if duration <= 0.0 {
        return (1.0, 1.0, 0.0, false);
    }
    let span = if pps > 0.0 { width / pps } else { duration }.min(duration);
    let value = clamp(view_start, 0.0, (duration - span).max(0.0));
    (duration, span, value, duration - span > 1e-3)
}

#[cfg(test)]
mod step_tests {
    use super::*;

    #[test]
    fn frame_step_is_configurable() {
        assert!((frame_delta(1, 1, 25.0) - 0.04).abs() < 1e-9);
        assert!((frame_delta(1, 5, 25.0) - 0.20).abs() < 1e-9);
        assert!((frame_delta(-1, 10, 25.0) + 0.40).abs() < 1e-9);
        assert!((frame_delta(1, 0, 25.0) - 0.04).abs() < 1e-9);
    }

    #[test]
    fn time_step_is_configurable() {
        assert!((time_delta(1, 0.5) - 0.5).abs() < 1e-9);
        assert!((time_delta(1, 2.0) - 2.0).abs() < 1e-9);
        assert!((time_delta(-1, 2.0) + 2.0).abs() < 1e-9);
    }

    #[test]
    fn scrollbar_appears_only_when_zoomed() {
        // 适应窗口：可见跨度=总时长，无需滚动
        let (_, page, value, need) = scroll_params(12.0, 1000.0, 1000.0 / 12.0, 0.0);
        assert!((page - 12.0).abs() < 1e-6);
        assert!((value - 0.0).abs() < 1e-6);
        assert!(!need);

        // 放大 10 倍：可见跨度 10 秒，可滚动范围 0..2 秒
        let (upper, page, value, need) = scroll_params(12.0, 1000.0, 100.0, 5.0);
        assert_eq!(upper, 12.0);
        assert!((page - 10.0).abs() < 1e-6);
        assert!((value - 2.0).abs() < 1e-6, "视图起点应被限制在可滚动范围内");
        assert!(need);

        let (_, _, value, _) = scroll_params(12.0, 1000.0, 100.0, 1.0);
        assert!((value - 1.0).abs() < 1e-6);

        let (_, _, value, need) = scroll_params(0.0, 1000.0, 1.0, 0.0);
        assert!((value - 0.0).abs() < 1e-6 && !need);
    }

    #[test]
    fn frame_view_zoom_limit() {
        let max = max_pps(25.0);
        assert!((max / 25.0 - FRAME_BAR_W).abs() < 1e-9, "最大倍率下每帧恰好一个长方条");

        let (p, f) = zoom_target(100.0, 1.3, max, false);
        assert!((p - 130.0).abs() < 1e-9 && !f);
        let (p, f) = zoom_target(390.0, 1.3, max, false);
        assert!((p - max).abs() < 1e-9 && !f, "先放大到最大");
        let (p, f) = zoom_target(max, 1.3, max, false);
        assert!((p - max).abs() < 1e-9 && f, "再放大进入帧查看");
        let (p, f) = zoom_target(max, 1.3, max, true);
        assert!((p - max).abs() < 1e-9 && f, "帧查看下继续放大不变化");
        let (p, f) = zoom_target(max, 1.0 / 1.3, max, true);
        assert!((p - max / 1.3).abs() < 1e-9 && !f, "缩小退出帧查看");
    }

    #[test]
    fn marker_hints_follow_overflow_and_position() {
        // 未溢出：不显示左右指示
        assert_eq!(marker_hint_states(0.0, 300.0, 300.0, 0.0), (false, false, false));
        // 溢出且位于最左：只能向右
        assert_eq!(marker_hint_states(0.0, 900.0, 300.0, 0.0), (true, false, true));
        // 溢出且位于中间：两侧都可滑
        assert_eq!(marker_hint_states(0.0, 900.0, 300.0, 300.0), (true, true, true));
        // 溢出且位于最右：只能向左
        assert_eq!(marker_hint_states(0.0, 900.0, 300.0, 600.0), (true, true, false));
    }

    #[test]
    fn frame_start_aligns_to_frame_boundary() {
        assert!((frame_start(0.41, 25.0) - 0.4).abs() < 1e-9);
        assert!((frame_start(0.4, 25.0) - 0.4).abs() < 1e-9);
        assert!((frame_start(0.399, 25.0) - 0.36).abs() < 1e-9);
        assert!((frame_start(1.03, 30.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn marker_labels_show_only_numbers() {
        assert_eq!(marker_labels(&[0.0, 1.0, 2.0, 5.0, 10.0], 10.0),
                   vec!["起", "1", "2", "3", "终"]);
        assert_eq!(marker_labels(&[0.0, 10.0], 10.0), vec!["起", "终"]);
    }

    #[test]
    fn playhead_center_view_is_clamped() {
        assert!((centered_view_start(50.0, 10.0, 100.0) - 45.0).abs() < 1e-9, "指针居中");
        assert_eq!(centered_view_start(2.0, 10.0, 100.0), 0.0, "靠近开头不越界");
        assert!((centered_view_start(99.0, 10.0, 100.0) - 90.0).abs() < 1e-9, "靠近末尾不越界");
    }

    #[test]
    fn color_conversions_roundtrip() {
        assert_eq!(rgba_to_hex(&hex_to_rgba("#FF8800")), "#FF8800");
        assert_eq!(rgba_to_ass(&ass_to_rgba("&H00FFFFFF")), "&H00FFFFFF");
        assert_eq!(rgba_to_hex(&ass_to_rgba("&H000000FF")), "#FF0000", "ASS 为 BGR 顺序");
        assert_eq!(rgba_to_hex(&hex_to_rgba("bad")), "#000000");
    }
}

fn spin(min: f64, max: f64, step: f64, value: f64, digits: u32) -> gtk4::SpinButton {
    let adj = gtk4::Adjustment::new(value, min, max, step, step * 10.0, 0.0);
    gtk4::SpinButton::new(Some(&adj), step, digits)
}

fn button(label: &str, class: &str) -> gtk4::Button {
    let b = gtk4::Button::with_label(label);
    b.add_css_class(class);
    b
}

fn row(parent: &gtk4::Box, label: &str, widget: &impl IsA<gtk4::Widget>) {
    let b = gtk4::Box::new(Orientation::Horizontal, 8);
    let l = gtk4::Label::new(Some(label));
    l.set_width_chars(20);
    l.set_xalign(0.0);
    b.append(&l);
    b.append(widget);
    parent.append(&b);
}

fn subtitles_load(path: &std::path::Path) -> Result<Vec<SubEntry>, String> {
    crate::subtitles::load(path)
}

fn parse_jump(s: &str) -> Option<f64> {
    crate::subtitles::parse_timestamp(s)
}

// ---------- 时间轴绘制 ----------
fn segment_at(d: &DrawData, x: f64, y: f64, w: i32) -> Option<usize> {
    if d.duration <= 0.0 || y < SEG_TOP || y > SEG_BOTTOM {
        return None;
    }
    let area_w = w.max(1) as f64;
    let pps = if d.px_per_sec > 0.0 { d.px_per_sec } else { area_w / d.duration };
    let t = d.view_start + x / pps;
    d.blocks.iter().position(|b| t >= b.start && t < b.end)
}

/// 交通指示牌式红圈红叉：白底 + 红环 + 红叉，用于醒目标记已删除段落。
fn draw_ban_sign(cr: &cairo::Context, cx: f64, cy: f64, r: f64) {
    let full = std::f64::consts::PI * 2.0;
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.arc(cx, cy, r, 0.0, full);
    let _ = cr.fill();
    cr.set_source_rgb(0.82, 0.08, 0.12);
    cr.set_line_width(2.2);
    cr.arc(cx, cy, r, 0.0, full);
    let _ = cr.stroke();
    let d = r * 0.62;
    cr.move_to(cx - d, cy - d);
    cr.line_to(cx + d, cy + d);
    cr.move_to(cx + d, cy - d);
    cr.line_to(cx - d, cy + d);
    let _ = cr.stroke();
    cr.set_line_width(1.0);
}

// ---------- 时间轴绘制：刻度 / 段带 / 标记 / 指针 ----------
fn draw_timeline(d: &DrawData, cr: &cairo::Context, w: i32, h: i32) {
    let (area_w, area_h) = (w as f64, h as f64);
    if area_w <= 0.0 || area_h <= 0.0 { return; }
    cr.set_source_rgb(0.96, 0.97, 0.99);
    cr.rectangle(0.0, 0.0, area_w, area_h);
    let _ = cr.fill();
    if d.duration <= 0.0 { return; }

    let pps = if d.px_per_sec > 0.0 { d.px_per_sec } else { area_w / d.duration };
    let x_of = |t: f64| (t - d.view_start) * pps;
    let y_axis = 58.0;

    // 帧查看模式：每帧一个窄竖长方条，连续排列构成时间轴背景，边界与帧时间严格吻合
    if d.frame_view {
        let fw = pps / d.fps;
        let n0 = (d.view_start * d.fps).floor() as i64 - 1;
        let n1 = ((d.view_start + area_w / pps) * d.fps).ceil() as i64 + 1;
        for n in n0..=n1 {
            let x = x_of(n as f64 / d.fps);
            if x + fw < 0.0 || x > area_w { continue; }
            cr.set_source_rgb(if n.rem_euclid(2) == 0 { 0.93 } else { 0.89 },
                              if n.rem_euclid(2) == 0 { 0.95 } else { 0.92 }, 0.98);
            cr.rectangle(x, 0.0, fw, area_h);
            let _ = cr.fill();
            cr.set_source_rgb(0.72, 0.78, 0.86);
            cr.move_to(x + fw, 0.0);
            cr.line_to(x + fw, area_h);
            let _ = cr.stroke();
        }
    }

    // 刻度：相邻标签间距约 90px
    let mut step = 1.0f64;
    while step * pps < 90.0 {
        step *= if step < 2.0 { 2.0 } else if step < 5.0 { 2.5 } else { 2.0 };
    }
    let first = (d.view_start / step).ceil() as i64;
    cr.set_font_size(10.0);
    let mut t = first as f64 * step;
    while t <= d.view_start + area_w / pps + step {
        let x = x_of(t);
        if x >= -20.0 && x <= area_w + 20.0 {
            cr.set_source_rgb(0.72, 0.76, 0.82);
            cr.move_to(x, SEG_TOP - 1.0);
            cr.line_to(x, area_h);
            let _ = cr.stroke();
            cr.set_source_rgb(0.36, 0.42, 0.50);
            cr.move_to(x + 3.0, 12.0);
            let _ = cr.show_text(&fmt_short(t));
        }
        t += step;
    }

    // 段带：与上方标记共用 x_of 坐标系，长度/位置严格一致并随缩放变化
    cr.set_font_size(11.0);
    for (i, b) in d.blocks.iter().enumerate() {
        let x1 = x_of(b.start).max(0.0);
        let x2 = x_of(b.end).min(area_w);
        if x2 <= x1 { continue; }
        let (r, g, br, dr, dg, db) = SEG_COLORS[i % SEG_COLORS.len()];
        if b.removed {
            cr.set_source_rgb(0.94, 0.50, 0.50);
        } else {
            cr.set_source_rgb(r, g, br);
        }
        cr.rectangle(x1, SEG_TOP, x2 - x1, SEG_BOTTOM - SEG_TOP);
        let _ = cr.fill();
        if d.selected == Some(i) {
            cr.set_source_rgb(0.12, 0.35, 0.75);
            cr.set_line_width(2.0);
            cr.rectangle(x1 + 1.0, SEG_TOP + 1.0, x2 - x1 - 2.0, SEG_BOTTOM - SEG_TOP - 2.0);
            let _ = cr.stroke();
            cr.set_line_width(1.0);
        } else {
            let (er, eg, eb) = if b.removed { (0.70, 0.10, 0.12) } else { (dr, dg, db) };
            cr.set_source_rgb(er, eg, eb);
            cr.rectangle(x1, SEG_TOP, x2 - x1, SEG_BOTTOM - SEG_TOP);
            let _ = cr.stroke();
        }
        if b.removed {
            // 交通指示牌式红圈红叉，避免与彩色保留段混淆
            let cy = (SEG_TOP + SEG_BOTTOM) / 2.0;
            let rad = (7.0f64).min((x2 - x1) / 2.0 - 1.0).max(4.0);
            draw_ban_sign(cr, (x1 + x2) / 2.0, cy, rad);
        } else if x2 - x1 >= 16.0 {
            // 保留段只显示序号；详细信息在 tooltip 中
            let label = format!("{}", i + 1);
            cr.set_source_rgb(0.15, 0.20, 0.28);
            cr.move_to((x1 + x2) / 2.0 - label.len() as f64 * 3.2, SEG_BOTTOM - 6.0);
            let _ = cr.show_text(&label);
        }
    }

    // 轴线
    cr.set_source_rgb(0.45, 0.50, 0.58);
    cr.move_to(0.0, y_axis);
    cr.line_to(area_w, y_axis);
    let _ = cr.stroke();

    // 标记
    for &c in &d.cuts {
        let x = x_of(c);
        if x < 0.0 || x > area_w { continue; }
        cr.set_source_rgb(0.15, 0.40, 0.85);
        cr.move_to(x, y_axis - 8.0);
        cr.line_to(x, y_axis + 8.0);
        let _ = cr.stroke();
        cr.move_to(x - 3.0, y_axis - 12.0);
        cr.line_to(x + 3.0, y_axis - 12.0);
        cr.line_to(x, y_axis - 7.0);
        let _ = cr.fill();
    }

    // 当前指针：普通模式为线，帧查看模式为与帧长方条同宽的指针块
    if d.frame_view {
        let fw = pps / d.fps;
        let x = x_of(frame_start(d.current, d.fps));
        if x + fw >= 0.0 && x <= area_w {
            cr.set_source_rgba(0.86, 0.16, 0.20, 0.22);
            cr.rectangle(x, SEG_TOP - 2.0, fw, area_h - SEG_TOP - 1.0);
            let _ = cr.fill();
            cr.set_source_rgb(0.78, 0.10, 0.14);
            cr.set_line_width(2.0);
            cr.rectangle(x + 1.0, SEG_TOP - 2.0, fw - 2.0, area_h - SEG_TOP - 2.0);
            let _ = cr.stroke();
            cr.set_line_width(1.0);
        }
    } else {
        let x = x_of(d.current);
        if x >= 0.0 && x <= area_w {
            cr.set_source_rgb(0.86, 0.16, 0.20);
            cr.move_to(x, SEG_TOP - 2.0);
            cr.line_to(x, area_h - 3.0);
            let _ = cr.stroke();
            cr.move_to(x - 5.0, SEG_TOP - 6.0);
            cr.line_to(x + 5.0, SEG_TOP - 6.0);
            cr.line_to(x, SEG_TOP - 1.0);
            let _ = cr.fill();
        }
    }
}
