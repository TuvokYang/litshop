//! Native libmpv media playback: one dedicated owner, bounded queues, no code execution
//! from an external viewer and no decoded frames or metadata stored in a unit.
use super::*;
use gpui::{AnyElement, img};
use litshop_media::{MediaOptions, MediaPlayer, MediaStatus};
#[derive(Clone)]
pub struct MediaSource {
    pub unit_id: String,
    pub attachment_id: String,
    pub version: u64,
    pub sha256: String,
    pub path: PathBuf,
    pub name: String,
}
enum Command {
    Play,
    Pause,
    Seek(f64),
    Volume(f64),
}
enum Event {
    Update {
        status: MediaStatus,
        image: Option<reader::PageImage>,
    },
    Error(String),
}
pub struct Media {
    source: MediaSource,
    tx: mpsc::SyncSender<Command>,
    rx: mpsc::Receiver<Event>,
    stop: Arc<AtomicBool>,
    status: Option<MediaStatus>,
    frame: Option<reader::PageImage>,
    error: Option<String>,
}
impl Drop for Media {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Media {
    fn open(source: MediaSource) -> Result<Self> {
        let (tx, commands) = mpsc::sync_channel(8);
        let (events, rx) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = stop.clone();
        let path = source.path.clone();
        std::thread::Builder::new()
            .name("native-media".into())
            .spawn(move || {
                let result = (|| -> Result<()> {
                    let mut media = MediaPlayer::open(&path, None, MediaOptions::default())?;
                    while !stop_worker.load(Ordering::Acquire) {
                        let mut force = false;
                        loop {
                            match commands.try_recv() {
                                Ok(Command::Play) => {
                                    media.play()?;
                                    force = true
                                }
                                Ok(Command::Pause) => {
                                    media.pause()?;
                                    force = true
                                }
                                Ok(Command::Seek(s)) => {
                                    media.seek(s)?;
                                    force = true
                                }
                                Ok(Command::Volume(v)) => media.set_volume(v)?,
                                Err(mpsc::TryRecvError::Empty) => break,
                                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                            }
                        }
                        let status = media.poll()?;
                        let pending = status.has_video && (force || media.frame_pending()?);
                        let image = if pending {
                            let width = status.width.unwrap_or(640).clamp(16, 960);
                            let height = ((status.height.unwrap_or(360) as f64
                                / status.width.unwrap_or(640).max(1) as f64)
                                * width as f64)
                                .round()
                                .clamp(16., 1080.) as u32;
                            let frame = media.render_frame(width, height)?;
                            let mut reply = reader::PageReply {
                                page: 1,
                                pages: 1,
                                width: frame.width,
                                height: frame.height,
                                rgba: frame.rgba,
                                text: String::new(),
                            };
                            Some(reader::PageImage::from_reply(&mut reply)?)
                        } else {
                            None
                        };
                        let paused = status.paused;
                        match events.try_send(Event::Update { status, image }) {
                            Err(mpsc::TrySendError::Disconnected(_)) => break,
                            _ => {}
                        }
                        std::thread::sleep(Duration::from_millis(if paused { 80 } else { 33 }));
                    }
                    Ok(())
                })();
                if let Err(e) = result {
                    let _ = events.send(Event::Error(format!("{e:#}")));
                }
            })?;
        Ok(Self {
            source,
            tx,
            rx,
            stop,
            status: None,
            frame: None,
            error: None,
        })
    }
    pub fn location(&self) -> reader_tabs::Location {
        reader_tabs::Location {
            unit: self.source.unit_id.clone(),
            attachment: self.source.attachment_id.clone(),
            version: self.source.version,
            title: self.source.name.clone(),
            cursor: reader_tabs::Cursor::Media {
                time_ms: (self
                    .status
                    .as_ref()
                    .and_then(|s| s.position_seconds)
                    .unwrap_or(0.)
                    .max(0.)
                    * 1000.)
                    .round() as u64,
            },
        }
    }
    pub(super) fn memory_location(&self)->Option<(reader_tabs::Location,&str)>{
        let time=self.status.as_ref()?.position_seconds?;
        if !time.is_finite()||time<0.||self.error.is_some(){return None;}
        Some((self.location(),self.source.sha256.as_str()))
    }
    fn send(&self, command: Command) -> Result<()> {
        self.tx
            .try_send(command)
            .map_err(|e| anyhow!("播放器忙或已关闭: {e}"))
    }
}
impl Workbench {
    pub fn open_media(
        &mut self,
        attachment_id: String,
        name: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let unit_id = self.selected_id()?;
        self.prepare_reader_open(&unit_id, &attachment_id, "media")?;
        let memory=self.tabs.pending_memory.clone();
        self.start_reader_open_job(
            crate::i18n::text("reader-label.media.verify-job"),
            false,
            (unit_id.clone(),attachment_id.clone(),None),
            move |lib, _| {
                let path = lib.verified_attachment_path(&unit_id, &attachment_id)?;
                let manifest=lib.load(&unit_id)?;
                let a=manifest.attachments.iter().find(|a|a.id==attachment_id).context("缺少媒体附件")?;
                if let Some(memory)=&memory{memory.match_original(&unit_id,&attachment_id,a,None,&a.sha256)?;}
                let version=a.version;let sha256=a.sha256.clone();
                Ok(jobs::Outcome {
                    media: Some(MediaSource {
                        unit_id,
                        attachment_id,
                        version,
                        sha256,
                        path,
                        name,
                    }),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn launch_media(&mut self, source: MediaSource, cx: &mut Context<Self>) -> Result<()> {
        let initial_seek = self
            .tabs
            .pending_location
            .as_ref()
            .and_then(|t| match t.cursor {
                reader_tabs::Cursor::Media { time_ms } => Some(time_ms),
                _ => None,
            });
        self.media = Some(Media::open(source)?);
        if let (Some(ms), Some(media)) = (initial_seek, self.media.as_ref()) {
            if ms > 0 {
                media.send(Command::Seek(ms as f64 / 1000.))?;
            }
        }

        self.reader = None;
        self.publication = None;
        self.finish_reader_open();
        self.media_serial = self.media_serial.wrapping_add(1);
        let serial = self.media_serial;
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(33)).await;
                let keep = weak.update(cx, |this, cx| {
                    if this.media_serial != serial {
                        return false;
                    }
                    let Some(m) = this.media.as_mut() else {
                        return false;
                    };
                    let mut changed = false;
                    loop {
                        match m.rx.try_recv() {
                            Ok(Event::Update { status, image }) => {
                                m.status = Some(status);
                                if let Some(image) = image {
                                    m.frame = Some(image);
                                }
                                changed = true;
                            }
                            Ok(Event::Error(error)) => {
                                m.error = Some(error);
                                changed = true;
                                break;
                            }
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => {
                                if m.error.is_none() {
                                    m.error = Some("本地播放器已结束".into());
                                }
                                cx.notify();
                                return false;
                            }
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                    m.error.is_none()
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }
    fn media_mark(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let media = self.media.as_ref().context("没有打开媒体")?;
        let seconds = media
            .status
            .as_ref()
            .and_then(|s| s.position_seconds)
            .context("尚未取得时间位置")?;
        let text = self.reader_comment_input.read(cx).value().to_string();
        anyhow::ensure!(!text.trim().is_empty(), "请输入媒体批注");
        let timestamp_ms = (seconds.max(0.) * 1000.).round() as u64;
        let unit_id = media.source.unit_id.clone();
        let attachment_id = media.source.attachment_id.clone();
        self.lib_mut()?.add_annotation(
            &unit_id,
            AnnotationInput {
                attachment_id,
                kind: "media_timestamp".into(),
                text,
                comment: String::new(),
                page: None,
                timestamp_ms: Some(timestamp_ms),
                anchor: serde_json::json!({"timestamp_ms":timestamp_ms}),
                color: None,
            },
        )?;
        self.refresh()?;
        Ok(())
    }
    pub fn render_media(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = self.media.as_ref().unwrap();
        let position = m
            .status
            .as_ref()
            .and_then(|s| s.position_seconds)
            .unwrap_or(0.);
        let duration = m
            .status
            .as_ref()
            .and_then(|s| s.duration_seconds)
            .unwrap_or(0.);
        let volume = m.status.as_ref().map(|s| s.volume).unwrap_or(100.);
        let paused = m.status.as_ref().is_none_or(|s| s.paused);
        let back = (position - 10.).max(0.);
        let fwd = (position + 10.).min(duration.max(position + 10.));
        let vol_down = (volume - 10.).max(0.);
        let vol_up = (volume + 10.).min(100.);
        div()
            .id("media-view")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(m.source.name.clone()))
            .child(muted(
                crate::i18n::text("ui.media-ui.built-in-libmpv-playback-original-media-is-read-only-frames-decode-in-th"),
            ))
            .children(m.error.as_ref().map(|e| muted(e.clone())))
            .children(m.frame.as_ref().map(|frame| {
                let width = frame.width.min(640) as f32;
                let height = width * frame.height as f32 / frame.width as f32;
                img(frame.image.clone()).w(px(width)).h(px(height))
            }))
            .child(muted(crate::i18n::format_text("dynamic.media.playback",&[("position",format!("{position:.2}")),("duration",format!("{duration:.2}")),("volume",format!("{volume:.0}"))])))
            .children(
                m.status
                    .as_ref()
                    .and_then(|s| s.subtitle.clone())
                    .map(|s| card().child(s)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("close-media", crate::i18n::action("close-media")).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.reader_comment_input.read(cx).value().trim().is_empty() {
                                this.close_active_view();
                            } else {
                                this.report(Err(anyhow!("请先保存或清空媒体批注草稿")), "");
                            }
                            cx.notify();
                        },
                    )))
                    .child(
                        button("play-toggle", if paused { crate::i18n::action("play-toggle-play") } else { crate::i18n::action("play-toggle") }).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Some(m) = &this.media {
                                    if let Err(e) = m.send(if paused {
                                        Command::Play
                                    } else {
                                        Command::Pause
                                    }) {
                                        this.report(Err(e), "");
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(button("seek-back", crate::i18n::action("seek-back")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(m) = &this.media {
                                if let Err(e) = m.send(Command::Seek(back)) {
                                    this.report(Err(e), "");
                                }
                            }
                            cx.notify();
                        },
                    )))
                    .child(button("seek-fwd", crate::i18n::action("seek-fwd")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(m) = &this.media {
                                if let Err(e) = m.send(Command::Seek(fwd)) {
                                    this.report(Err(e), "");
                                }
                            }
                            cx.notify();
                        },
                    )))
                    .child(button("volume-down", crate::i18n::action("volume-down")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(m) = &this.media {
                                if let Err(e) = m.send(Command::Volume(vol_down)) {
                                    this.report(Err(e), "");
                                }
                            }
                            cx.notify();
                        },
                    )))
                    .child(button("volume-up", crate::i18n::action("volume-up")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(m) = &this.media {
                                if let Err(e) = m.send(Command::Volume(vol_up)) {
                                    this.report(Err(e), "");
                                }
                            }
                            cx.notify();
                        },
                    ))),
            )
            .child(Input::new(&self.reader_comment_input))
            .child(
                button("media-mark", crate::i18n::action("media-mark")).on_click(cx.listener(
                    |this, _, window, cx| {
                        let res = this.media_mark(cx);
                        if res.is_ok() {
                            this.reader_comment_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        this.report(res, crate::i18n::text("status.independent-media-time-annotation-saved"));
                        cx.notify();
                    },
                )),
            )
            .into_any_element()
    }
}
