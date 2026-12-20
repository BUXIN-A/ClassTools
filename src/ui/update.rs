//! 更新窗口：检查 GitHub Release、下载 zip 并安装重启。
//!
//! 视口 `app.update`：非透明、无系统边框、显示任务栏按钮、固定 600x640；
//! 自绘深色面板与自定义标题栏（拖动由系统 `StartDrag` 执行，最小化/关闭自绘）。
//!
//! 状态机：[`Stage`]
//!
//! ```text
//! Idle ──自动检查──▶ Checking ──有新版──▶ Available ──下载──▶ Downloading ──完成──▶ Downloaded
//!                        │                                      │
//!                        ├──已是最新──▶ UpToDate                 └──取消──▶ Available
//!                        └──失败────▶ Error ◀──────────────────失败（可换线路重试）
//! ```
//!
//! 关闭窗口只隐藏视口，下载在后台继续（再次打开可看到进度或结果）；
//! 点击“安装并重启”后由辅助脚本接管，App 收到 [`UpdateAction::Exit`] 保存配置后退出。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{
    Align, Align2, Context, CornerRadius, FontId, Layout, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, ViewportCommand, pos2, vec2,
};

use crate::core::VERSION;
use crate::core::config::UpdateConfig;
use crate::core::http::{DownloadOutcome, HttpClient};
use crate::core::theme;
use crate::core::update::{self, ReleaseAsset, ReleaseInfo};
use crate::ui::floating::{self, FloatingWindow};
use crate::ui::icons::{self, Icon};

/// 视口唯一标识。
const VIEWPORT_ID: &str = "app.update";
/// 窗口标题。
const WINDOW_TITLE: &str = "检查更新";
/// 初始窗口宽度（逻辑像素）。
const WINDOW_WIDTH: f32 = 600.0;
/// 初始窗口高度（逻辑像素）。
const WINDOW_HEIGHT: f32 = 640.0;
/// 面板圆角。
const PANEL_RADIUS: u8 = 12;
/// 面板内边距。
const PADDING: f32 = 16.0;
/// 标题栏高度。
const HEADER_HEIGHT: f32 = 44.0;
/// 标题栏右侧按钮占用宽度（该区域不参与拖动）。
const BUTTONS_WIDTH: f32 = 72.0;
/// 标题栏按钮尺寸。
const TITLE_BUTTON_SIZE: [f32; 2] = [28.0, 24.0];
/// 更新说明滚动区最大高度。
const NOTES_HEIGHT: f32 = 200.0;
/// 附件行高度。
const ASSET_ROW_HEIGHT: f32 = 34.0;
/// 附件列表最大高度。
const ASSET_LIST_HEIGHT: f32 = 120.0;
/// 底部按钮区高度。
const FOOTER_HEIGHT: f32 = 40.0;

/// 更新流程阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// 尚未检查（打开窗口后立即进入检查）。
    Idle,
    /// 正在检查更新。
    Checking,
    /// 发现新版本，等待选择附件并下载。
    Available,
    /// 正在下载。
    Downloading,
    /// 下载并校验完成，可安装。
    Downloaded,
    /// 已是最新版本。
    UpToDate,
    /// 检查或下载失败。
    Error,
}

/// 窗口请求 App 执行的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    /// 无动作。
    None,
    /// 安装脚本已启动，请求退出进程以便替换文件。
    Exit,
}

/// 后台下载线程回传的消息。
enum DownloadMsg {
    /// 已下载字节与总字节（`None` 表示服务器未提供长度）。
    Progress(u64, Option<u64>),
    /// 结束：成功返回保存路径，失败返回中文原因。
    Finished(Result<PathBuf, String>),
    /// 用户取消。
    Canceled,
}

/// 更新窗口状态（由 App 持有，跨帧保留）。
#[derive(Default)]
pub struct UpdateState {
    /// 视口是否可见。
    visible: bool,
    /// 当前阶段。
    stage: Option<Stage>,
    /// 最新 Release（检查成功时有值）。
    released: Option<ReleaseInfo>,
    /// 可下载附件（已按 zip 优先过滤）。
    assets: Vec<ReleaseAsset>,
    /// 当前选中的附件下标。
    selected: usize,
    /// 错误信息。
    message: Option<String>,
    /// 中性提示（如已取消下载）。
    hint: Option<String>,
    /// 检查线程接收端。
    check_rx: Option<Receiver<Result<Option<ReleaseInfo>, String>>>,
    /// 下载线程接收端。
    download_rx: Option<Receiver<DownloadMsg>>,
    /// 下载取消标志。
    cancel: Option<Arc<AtomicBool>>,
    /// 下载进度（已下载, 总大小）。
    progress: (u64, Option<u64>),
    /// 下载完成的文件路径。
    saved: Option<PathBuf>,
    /// 上次下载是否使用镜像。
    last_used_mirror: bool,
    /// 上次下载的附件下标（用于失败后换线路重试）。
    last_asset: Option<usize>,
    /// 本次下载强制使用的线路（`None` 表示按配置）。
    force_line: Option<bool>,
    /// 是否已发送开始拖动命令。
    dragging: bool,
}

impl UpdateState {
    /// 当前阶段（默认 Idle）。
    fn stage(&self) -> Stage {
        self.stage.unwrap_or(Stage::Idle)
    }

    /// 视口是否可见。
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// 显示更新窗口；首次打开时自动检查更新。
    pub fn open(&mut self) {
        self.visible = true;
        self.dragging = false;
        // 已有检查结果或正在下载/待安装时保持现状，避免丢失进度
        if self.released.is_none()
            && !matches!(self.stage(), Stage::Downloading | Stage::Downloaded)
        {
            self.stage = Some(Stage::Idle);
        }
    }

    /// 隐藏视口（下载继续在后台进行）。
    pub fn hide(&mut self) {
        self.visible = false;
        self.dragging = false;
    }

    /// 后台线程是否在检查更新。
    fn checking(&self) -> bool {
        self.check_rx.is_some()
    }

    /// 后台线程是否在下载。
    fn downloading(&self) -> bool {
        self.download_rx.is_some()
    }

    /// 设置错误信息并进入错误阶段。
    fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        log::warn!("更新流程失败：{message}");
        self.message = Some(message);
        self.hint = None;
        self.stage = Some(Stage::Error);
    }

    /// 开始检查更新（后台线程）。
    fn start_check(&mut self, http: &HttpClient) {
        if self.checking() {
            return;
        }
        self.stage = Some(Stage::Checking);
        self.released = None;
        self.assets.clear();
        self.selected = 0;
        self.message = None;
        self.hint = None;
        self.saved = None;
        self.progress = (0, None);

        let http = http.clone();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("update-check".to_string())
            .spawn(move || {
                let result = match update::check_latest(&http) {
                    Ok(Some(info)) => Ok(Some(info)),
                    Ok(None) => Ok(None),
                    Err(err) => Err(err.to_string()),
                };
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.check_rx = Some(rx);
                log::info!("开始检查更新：{}", update::API_LATEST_URL);
            }
            Err(err) => self.fail(format!("无法启动检查线程：{err}")),
        }
    }

    /// 开始下载当前选中的附件（后台线程）。
    fn start_download(&mut self, http: &HttpClient, config: &UpdateConfig) {
        if self.downloading() {
            return;
        }
        let Some(asset) = self.assets.get(self.selected).cloned() else {
            self.fail("没有可下载的附件，请前往发布页手动下载");
            return;
        };

        let use_mirror = self.force_line.take().unwrap_or(config.mirror_enabled)
            && update::mirror_available(&config.mirror_prefix);
        let url = update::download_url(
            &asset.browser_download_url,
            use_mirror,
            &config.mirror_prefix,
        );
        let dest = update::unique_path(&update::downloads_dir(), &asset.name);

        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let http = http.clone();
        let expected = asset.size;
        let saved = dest.clone();
        let spawned = std::thread::Builder::new()
            .name("update-download".to_string())
            .spawn(move || {
                let progress_tx = tx.clone();
                let result = update::download_asset(
                    &http,
                    &url,
                    &saved,
                    expected,
                    &thread_cancel,
                    |done, total| {
                        let _ = progress_tx.send(DownloadMsg::Progress(done, total));
                    },
                );
                let message = match result {
                    Ok(DownloadOutcome::Completed) => DownloadMsg::Finished(Ok(saved)),
                    Ok(DownloadOutcome::Canceled) => DownloadMsg::Canceled,
                    Err(err) => DownloadMsg::Finished(Err(err.to_string())),
                };
                let _ = tx.send(message);
            });
        match spawned {
            Ok(_) => {
                self.cancel = Some(cancel);
                self.download_rx = Some(rx);
                self.progress = (0, None);
                self.saved = None;
                self.message = None;
                self.hint = None;
                self.last_used_mirror = use_mirror;
                self.last_asset = Some(self.selected);
                self.stage = Some(Stage::Downloading);
                log::info!(
                    "开始下载更新附件 {}（{}）",
                    asset.name,
                    if use_mirror {
                        "镜像线路"
                    } else {
                        "直连 GitHub"
                    }
                );
            }
            Err(err) => self.fail(format!("无法启动下载线程：{err}")),
        }
    }

    /// 请求取消下载。
    fn cancel_download(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
            log::info!("已请求取消下载");
        }
    }

    /// 轮询后台线程结果。
    fn poll(&mut self, ctx: &Context) {
        if let Some(receiver) = self.check_rx.take() {
            match receiver.try_recv() {
                Ok(Ok(Some(info))) => {
                    let version = info.version().to_string();
                    let assets = update::pick_release_assets(&info.assets);
                    log::info!("发现新版本 {}，可用附件 {} 个", info.tag_name, assets.len());
                    self.released = Some(info);
                    self.assets = assets;
                    self.selected = 0;
                    self.message = None;
                    self.hint = None;
                    self.stage = Some(Stage::Available);
                    log::debug!("待下载版本 {version}");
                }
                Ok(Ok(None)) => {
                    log::info!("检查更新完成：当前已是最新版本 {VERSION}");
                    self.released = None;
                    self.assets.clear();
                    self.message = None;
                    self.hint = None;
                    self.stage = Some(Stage::UpToDate);
                }
                Ok(Err(err)) => self.fail(err),
                Err(TryRecvError::Empty) => self.check_rx = Some(receiver),
                Err(TryRecvError::Disconnected) => self.fail("检查更新线程意外结束，请重试"),
            }
            ctx.request_repaint();
        }

        if let Some(receiver) = self.download_rx.take() {
            loop {
                match receiver.try_recv() {
                    Ok(DownloadMsg::Progress(done, total)) => {
                        self.progress = (done, total);
                    }
                    Ok(DownloadMsg::Finished(Ok(path))) => {
                        let size = std::fs::metadata(&path).map(|meta| meta.len()).ok();
                        log::info!("更新附件已保存到 {}", path.display());
                        self.progress = (size.unwrap_or(self.progress.0), size.or(self.progress.1));
                        self.saved = Some(path);
                        self.cancel = None;
                        self.stage = Some(Stage::Downloaded);
                    }
                    Ok(DownloadMsg::Finished(Err(err))) => {
                        self.cancel = None;
                        self.fail(err);
                    }
                    Ok(DownloadMsg::Canceled) => {
                        self.cancel = None;
                        self.progress = (0, None);
                        self.hint = Some("下载已取消，未完成的文件已删除".to_string());
                        self.stage = Some(Stage::Available);
                    }
                    Err(TryRecvError::Empty) => {
                        self.download_rx = Some(receiver);
                        break;
                    }
                    Err(TryRecvError::Disconnected) => {
                        if self.stage() == Stage::Downloading {
                            self.fail("下载线程意外结束，请重试");
                        }
                        break;
                    }
                }
            }
            ctx.request_repaint();
        }

        if matches!(self.stage(), Stage::Checking | Stage::Downloading) {
            ctx.request_repaint();
        }
    }

    /// 生成安装计划并启动辅助脚本；成功后请求 App 退出。
    fn start_install(&mut self) -> UpdateAction {
        let Some(zip) = self.saved.clone() else {
            self.fail("安装包不存在，请重新下载");
            return UpdateAction::None;
        };
        let plan = match update::prepare_install(&zip) {
            Ok(plan) => plan,
            Err(err) => {
                self.message = Some(err.to_string());
                log::warn!("准备安装失败：{err}");
                return UpdateAction::None;
            }
        };
        log::info!(
            "准备安装更新：{} → {}",
            plan.zip.display(),
            plan.dest.display()
        );
        if let Err(err) = update::spawn_install(&plan) {
            self.message = Some(err.to_string());
            log::warn!("启动安装脚本失败：{err}");
            return UpdateAction::None;
        }
        UpdateAction::Exit
    }

    /// 打开发布页。
    fn open_page(&self) {
        let url = self
            .released
            .as_ref()
            .map(|info| info.page_url())
            .unwrap_or(update::RELEASES_URL);
        open_url(url);
    }

    /// 绘制窗口；返回 App 需要执行的动作。
    fn draw(
        &mut self,
        ctx: &Context,
        ui: &mut Ui,
        config: &UpdateConfig,
        http: &HttpClient,
    ) -> UpdateAction {
        let rect = ui.max_rect();
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(PANEL_RADIUS), theme::PANEL);
        painter.rect_stroke(
            rect,
            CornerRadius::same(PANEL_RADIUS),
            Stroke::new(1.0_f32, theme::BORDER),
            StrokeKind::Inside,
        );

        let header = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER_HEIGHT));
        let body = Rect::from_min_max(
            pos2(rect.left() + PADDING, header.bottom() + 4.0),
            pos2(rect.right() - PADDING, rect.bottom() - PADDING),
        );

        if self.title_bar(ctx, ui, header) {
            self.hide();
            return UpdateAction::None;
        }
        self.body(ui, body, config, http)
    }

    /// 标题栏：标题、最小化、关闭，空白处可拖动窗口。返回是否请求关闭。
    fn title_bar(&mut self, ctx: &Context, ui: &mut Ui, rect: Rect) -> bool {
        let drag_rect =
            Rect::from_min_max(rect.min, pos2(rect.right() - BUTTONS_WIDTH, rect.bottom()));
        let response = ui.interact(
            drag_rect,
            egui::Id::new("update.header"),
            Sense::click_and_drag(),
        );
        if response.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            self.dragging = true;
        }
        if self.dragging && (response.drag_stopped() || ctx.input(|i| i.pointer.any_released())) {
            self.dragging = false;
        }

        let mut close = false;
        let inner = Rect::from_min_max(
            pos2(rect.left() + PADDING, rect.top()),
            pos2(rect.right() - PADDING, rect.bottom()),
        );
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(WINDOW_TITLE)
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if title_button(ui, "×", "关闭").clicked() {
                        close = true;
                    }
                    if title_button(ui, "—", "最小化").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                });
            });
        });
        close
    }

    /// 内容区：版本信息、各阶段正文与底部按钮。
    fn body(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        config: &UpdateConfig,
        http: &HttpClient,
    ) -> UpdateAction {
        // 正文与底部按钮使用固定矩形布局：底部按钮永远贴底，
        // 不依赖父布局的游标推进，避免内容长度变化导致按钮被挤出窗口
        let content_rect = Rect::from_min_max(
            pos2(rect.left(), rect.top()),
            pos2(rect.right(), rect.bottom() - FOOTER_HEIGHT - 6.0),
        );
        let footer_rect = Rect::from_min_max(
            pos2(rect.left(), rect.bottom() - FOOTER_HEIGHT),
            pos2(rect.right(), rect.bottom()),
        );

        ui.scope_builder(UiBuilder::new().max_rect(content_rect), |ui| {
            ui.vertical(|ui| {
                self.version_line(ui);
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);
                self.content(ui, config);
            });
        });

        let mut action = UpdateAction::None;
        ui.scope_builder(UiBuilder::new().max_rect(footer_rect), |ui| {
            action = self.footer(ui, config, http);
        });
        action
    }

    /// 当前版本 / 最新版本 / 发布时间。
    fn version_line(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("当前版本 {VERSION}"))
                    .strong()
                    .color(theme::TEXT),
            );
            if let Some(info) = &self.released {
                ui.label(
                    RichText::new(format!("最新版本 {}", info.tag_name.trim()))
                        .strong()
                        .color(theme::ACCENT),
                );
                ui.label(
                    RichText::new(format!("发布于 {}", format_published(&info.published_at)))
                        .small()
                        .color(theme::TEXT_WEAK),
                );
            } else if self.stage() == Stage::Checking {
                ui.spinner();
                ui.label(
                    RichText::new("正在检查更新…")
                        .small()
                        .color(theme::TEXT_WEAK),
                );
            }
        });
    }

    /// 按阶段绘制正文。
    fn content(&mut self, ui: &mut Ui, config: &UpdateConfig) {
        match self.stage() {
            Stage::Idle | Stage::Checking => {
                ui.add_space(24.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("正在从 GitHub 获取最新版本信息…").color(theme::TEXT));
                });
            }
            Stage::UpToDate => {
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
                    icons::paint(ui.painter(), rect, Icon::Check, theme::ACCENT, 1.8);
                    ui.label(
                        RichText::new("当前已是最新版本")
                            .size(16.0)
                            .color(theme::TEXT),
                    );
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("版本 {VERSION}"))
                        .small()
                        .color(theme::TEXT_WEAK),
                );
            }
            Stage::Available => self.available_content(ui, config),
            Stage::Downloading => self.downloading_content(ui),
            Stage::Downloaded => self.downloaded_content(ui),
            Stage::Error => self.error_content(ui),
        }
    }

    /// 发现新版本：更新说明 + 附件列表。
    fn available_content(&mut self, ui: &mut Ui, config: &UpdateConfig) {
        let (title, body) = match &self.released {
            Some(info) => (info.title().to_string(), info.body.clone()),
            None => (String::new(), String::new()),
        };
        if !title.is_empty() {
            ui.label(RichText::new(title).strong().size(14.0).color(theme::TEXT));
            ui.add_space(2.0);
        }

        // 更新说明：纯文本展示，避免把 Markdown 渲染成富文本
        let notes = if body.trim().is_empty() {
            "该版本未提供更新说明。".to_string()
        } else {
            body
        };
        ScrollArea::vertical()
            .id_salt("update.notes")
            .max_height(NOTES_HEIGHT)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    egui::Label::new(RichText::new(notes).color(theme::TEXT_WEAK))
                        .wrap()
                        .selectable(true),
                );
            });

        ui.add_space(6.0);
        ui.label(
            RichText::new("选择要下载的附件")
                .strong()
                .color(theme::TEXT),
        );
        ui.label(
            RichText::new(format!(
                "保存到系统“下载”文件夹 · 当前线路：{}",
                if model_mirror(config) {
                    format!("镜像 {}", config.mirror_prefix.trim())
                } else {
                    "直连 GitHub".to_string()
                }
            ))
            .small()
            .color(theme::TEXT_WEAK),
        );
        ui.add_space(4.0);

        if self.assets.is_empty() {
            ui.label(
                RichText::new("该版本未提供 zip 附件，请点击“打开发布页”手动下载。")
                    .color(theme::TEXT_WEAK),
            );
            return;
        }

        ScrollArea::vertical()
            .id_salt("update.assets")
            .max_height(ASSET_LIST_HEIGHT)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (index, asset) in self.assets.iter().enumerate() {
                    if asset_row(ui, asset, index == self.selected).clicked() {
                        self.selected = index;
                    }
                    ui.add_space(4.0);
                }
            });

        if let Some(hint) = &self.hint {
            ui.add_space(2.0);
            ui.label(RichText::new(hint).small().color(theme::TEXT_WEAK));
        }
    }

    /// 下载中：文件名、线路与进度。
    fn downloading_content(&mut self, ui: &mut Ui) {
        let name = self
            .assets
            .get(self.selected)
            .map(|asset| asset.name.clone())
            .unwrap_or_default();
        let (done, total) = self.progress;

        ui.add_space(8.0);
        ui.label(
            RichText::new("正在下载更新文件")
                .size(15.0)
                .color(theme::TEXT),
        );
        ui.label(RichText::new(name).small().color(theme::TEXT_WEAK));
        ui.label(
            RichText::new(format!(
                "线路：{}",
                if self.last_used_mirror {
                    "镜像"
                } else {
                    "直连 GitHub"
                }
            ))
            .small()
            .color(theme::TEXT_WEAK),
        );
        ui.add_space(8.0);

        match total {
            Some(total) if total > 0 => {
                let fraction = (done as f32 / total as f32).clamp(0.0, 1.0);
                let percent = (fraction * 100.0).round() as u32;
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(ui.available_width())
                        .text(format!("{percent}%")),
                );
                ui.label(
                    RichText::new(format!("{} / {}", format_bytes(done), format_bytes(total)))
                        .small()
                        .color(theme::TEXT_WEAK),
                );
            }
            _ => {
                // 镜像常见分块传输：服务器不返回长度时只显示已下载大小
                ui.add(egui::ProgressBar::new(0.0).desired_width(ui.available_width()));
                ui.label(
                    RichText::new(format!("已下载 {}", format_bytes(done)))
                        .small()
                        .color(theme::TEXT_WEAK),
                );
            }
        }

        ui.add_space(6.0);
        ui.label(
            RichText::new("关闭窗口不会中断下载，可再次从关于页打开查看进度。")
                .small()
                .color(theme::TEXT_WEAK),
        );
    }

    /// 下载完成：保存路径与安装提示。
    fn downloaded_content(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.label(RichText::new("下载完成").size(15.0).color(theme::TEXT));
        ui.add_space(2.0);
        ui.label(
            RichText::new("文件已保存到：")
                .small()
                .color(theme::TEXT_WEAK),
        );
        let path = self
            .saved
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        ui.add(
            egui::Label::new(RichText::new(path).color(theme::TEXT))
                .wrap()
                .selectable(true),
        );

        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "点击“安装并重启”后程序会退出，辅助脚本解压覆盖安装目录并自动启动；\
                 config.json 与 data、temp、log 目录保持不变，被替换的旧文件备份为 .old，下次启动自动清理。",
            )
            .small()
            .color(theme::TEXT_WEAK),
        );

        if let Some(message) = &self.message {
            ui.add_space(6.0);
            ui.label(RichText::new(message).color(ui.visuals().error_fg_color));
        }
    }

    /// 失败：原因与可选操作。
    fn error_content(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.label(RichText::new("更新未完成").size(15.0).color(theme::TEXT));
        ui.add_space(4.0);
        let message = self
            .message
            .clone()
            .unwrap_or_else(|| "未知错误，请稍后重试".to_string());
        ui.add(
            egui::Label::new(RichText::new(message).color(ui.visuals().error_fg_color))
                .wrap()
                .selectable(true),
        );

        ui.add_space(6.0);
        let tip = match self.last_asset {
            Some(_) => {
                if self.last_used_mirror {
                    "可切换回“直连重试”，或在发布页手动下载。"
                } else {
                    "可改用镜像线路重试，或在发布页手动下载。"
                }
            }
            None => "可稍后重试，或前往发布页查看最新版本。",
        };
        ui.label(RichText::new(tip).small().color(theme::TEXT_WEAK));
    }

    /// 底部按钮区。
    fn footer(&mut self, ui: &mut Ui, config: &UpdateConfig, http: &HttpClient) -> UpdateAction {
        let mut action = UpdateAction::None;
        ui.horizontal(|ui| {
            match self.stage() {
                Stage::Available => {
                    let enabled = !self.assets.is_empty() && !self.downloading();
                    if ui.add_enabled(enabled, primary_button("下载")).clicked() {
                        self.start_download(http, config);
                    }
                    if ui.button("打开发布页").clicked() {
                        self.open_page();
                    }
                }
                Stage::Downloading => {
                    if ui.button("取消下载").clicked() {
                        self.cancel_download();
                    }
                }
                Stage::Downloaded => {
                    if ui.add(primary_button("安装并重启")).clicked() {
                        action = self.start_install();
                    }
                    if ui.button("打开发布页").clicked() {
                        self.open_page();
                    }
                }
                Stage::UpToDate => {
                    if ui.button("重新检查").clicked() {
                        self.start_check(http);
                    }
                    if ui.button("打开发布页").clicked() {
                        self.open_page();
                    }
                }
                Stage::Error => {
                    if self.last_asset.is_some() {
                        // 失败重试：换到另一条线路；未配置镜像前缀时直接重下
                        let mirror_possible = update::mirror_available(&config.mirror_prefix);
                        let (label, target_mirror) = if self.last_used_mirror {
                            ("直连重试", false)
                        } else if mirror_possible {
                            ("换镜像重试", true)
                        } else {
                            ("重新下载", false)
                        };
                        if ui.add(primary_button(label)).clicked() {
                            self.force_line = Some(target_mirror);
                            if let Some(index) = self.last_asset {
                                self.selected = index;
                            }
                            self.start_download(http, config);
                        }
                    } else if ui.add(primary_button("重新检查")).clicked() {
                        self.start_check(http);
                    }
                    if ui.button("打开发布页").clicked() {
                        self.open_page();
                    }
                }
                Stage::Idle | Stage::Checking => {
                    ui.label(
                        RichText::new("检查更新中，请稍候…")
                            .small()
                            .color(theme::TEXT_WEAK),
                    );
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("仓库 {}/{}", update::REPO_OWNER, update::REPO_NAME))
                        .small()
                        .color(theme::TEXT_DISABLED),
                );
            });
        });
        action
    }
}

/// 绘制更新窗口；`state.visible` 为假时不创建视口。
pub fn show(
    ctx: &Context,
    state: &mut UpdateState,
    config: &UpdateConfig,
    http: &HttpClient,
) -> UpdateAction {
    state.poll(ctx);
    if !state.visible {
        return UpdateAction::None;
    }
    // 打开即自动检查（仅在尚未得到结果时）
    if state.stage() == Stage::Idle && !state.checking() {
        state.start_check(http);
    }

    let spec = FloatingWindow::new(VIEWPORT_ID, WINDOW_TITLE, vec2(WINDOW_WIDTH, WINDOW_HEIGHT))
        .transparent(false)
        .decorations(false)
        .resizable(false)
        .taskbar(true);

    let mut action = UpdateAction::None;
    let mut close_requested = false;
    floating::show(ctx, &spec, |ctx, ui| {
        // 系统关闭请求（Alt+F4、任务栏关闭）等同标题栏关闭：只隐藏视口
        if ctx.input(|input| input.viewport().close_requested()) {
            close_requested = true;
            return;
        }
        action = state.draw(ctx, ui, config, http);
    });

    if close_requested {
        state.hide();
        return UpdateAction::None;
    }
    action
}

/// 配置与实际前缀共同决定是否使用镜像。
fn model_mirror(config: &UpdateConfig) -> bool {
    config.mirror_enabled && update::mirror_available(&config.mirror_prefix)
}

/// 标题栏小按钮。
fn title_button(ui: &mut Ui, text: &str, tooltip: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(theme::TEXT))
            .frame(false)
            .min_size(vec2(TITLE_BUTTON_SIZE[0], TITLE_BUTTON_SIZE[1])),
    )
    .on_hover_text(tooltip)
}

/// 主按钮样式。
fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(egui::Color32::WHITE)).fill(theme::ACCENT)
}

/// 附件行：名称 + 大小，选中时高亮。
fn asset_row(ui: &mut Ui, asset: &ReleaseAsset, selected: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, ASSET_ROW_HEIGHT), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            theme::ACCENT.gamma_multiply(0.28)
        } else {
            theme::BACKGROUND
        };
        let stroke = if selected {
            theme::ACCENT
        } else {
            theme::BORDER
        };
        let radius = CornerRadius::same(8);
        ui.painter().rect_filled(rect, radius, fill);
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, stroke),
            StrokeKind::Inside,
        );

        let size_text = if asset.size > 0 {
            format_bytes(asset.size)
        } else {
            "未知大小".to_string()
        };
        ui.painter().text(
            pos2(rect.left() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            &asset.name,
            FontId::proportional(13.0),
            theme::TEXT,
        );
        ui.painter().text(
            pos2(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            size_text,
            FontId::proportional(12.0),
            theme::TEXT_WEAK,
        );
    }
    response.on_hover_text(&asset.name)
}

/// 字节数 → 可读文本。
fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// ISO 时间 → `YYYY-MM-DD HH:MM`。
fn format_published(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return "未知".to_string();
    }
    let text = text.trim_end_matches('Z').replace('T', " ");
    text.split('.').next().unwrap_or(&text).to_string()
}

/// 用默认浏览器打开链接（不弹控制台，也不受链接特殊字符影响）。
fn open_url(url: &str) {
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    match std::process::Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .spawn()
    {
        Ok(_) => log::info!("已在浏览器中打开 {url}"),
        Err(err) => log::warn!("打开链接 {url} 失败：{err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用状态：跳过网络，直接进入指定阶段。
    fn state_at(stage: Stage) -> UpdateState {
        let mut state = UpdateState {
            visible: true,
            stage: Some(stage),
            ..UpdateState::default()
        };
        state.released = Some(ReleaseInfo {
            tag_name: "v2.1.0".to_string(),
            name: "ClassTools 2.1.0".to_string(),
            body: "### 新增\n- 更新窗口".to_string(),
            html_url: "https://github.com/BUXIN-A/ClassTools/releases/tag/v2.1.0".to_string(),
            published_at: "2026-12-01T08:00:00Z".to_string(),
            assets: vec![ReleaseAsset {
                name: "ClassTools-v2.1.0-win64.zip".to_string(),
                size: 1024,
                browser_download_url: "https://example.com/a.zip".to_string(),
                content_type: "application/zip".to_string(),
            }],
        });
        state.assets =
            update::pick_release_assets(&state.released.as_ref().expect("release").assets);
        state
    }

    #[test]
    fn stage_progression_helpers() {
        let mut state = UpdateState::default();
        assert!(!state.is_visible());
        assert_eq!(state.stage(), Stage::Idle);
        assert!(!state.checking());
        assert!(!state.downloading());

        state.open();
        assert!(state.is_visible());
        assert_eq!(state.stage(), Stage::Idle);

        state.hide();
        assert!(!state.is_visible());

        // 下载中重新打开不会重置阶段
        state.stage = Some(Stage::Downloading);
        state.open();
        assert_eq!(state.stage(), Stage::Downloading);
    }

    #[test]
    fn fail_switches_to_error_stage() {
        let mut state = state_at(Stage::Available);
        state.fail("网络不可用");
        assert_eq!(state.stage(), Stage::Error);
        assert_eq!(state.message.as_deref(), Some("网络不可用"));
        assert!(state.hint.is_none());
    }

    #[test]
    fn renders_every_stage_without_panic() {
        let ctx = Context::default();
        let http = HttpClient::new("test");
        let config = UpdateConfig::default();
        for stage in [
            Stage::UpToDate,
            Stage::Available,
            Stage::Downloading,
            Stage::Downloaded,
            Stage::Error,
        ] {
            let mut state = state_at(stage);
            if stage == Stage::Downloaded {
                state.saved = Some(PathBuf::from("C:\\Users\\demo\\Downloads\\a.zip"));
            }
            if stage == Stage::Error {
                state.message = Some("请求超时".to_string());
                state.last_asset = Some(0);
            }
            let mut action = UpdateAction::Exit;
            let _ = ctx.run(Default::default(), |ctx| {
                action = show(ctx, &mut state, &config, &http);
            });
            assert_eq!(action, UpdateAction::None, "阶段 {stage:?} 不应退出进程");
            assert!(state.is_visible(), "阶段 {stage:?} 不应自行隐藏");
        }
    }

    #[test]
    fn idle_stage_hides_without_network() {
        // 不可见时既不检查也不绘制
        let ctx = Context::default();
        let http = HttpClient::new("test");
        let config = UpdateConfig::default();
        let mut state = UpdateState::default();
        let mut action = UpdateAction::Exit;
        let _ = ctx.run(Default::default(), |ctx| {
            action = show(ctx, &mut state, &config, &http);
        });
        assert_eq!(action, UpdateAction::None);
        assert!(!state.checking(), "不可见时不应发起检查");
    }

    #[test]
    fn format_helpers_are_readable() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(
            format_published("2026-12-01T08:00:00Z"),
            "2026-12-01 08:00:00"
        );
        assert_eq!(format_published(""), "未知");
    }

    #[test]
    fn mirror_decision_follows_config() {
        let mut config = UpdateConfig::default();
        assert!(model_mirror(&config));
        config.mirror_prefix = "   ".to_string();
        assert!(!model_mirror(&config));
        config.mirror_prefix = "https://gh-proxy.com/".to_string();
        config.mirror_enabled = false;
        assert!(!model_mirror(&config));
    }
}
