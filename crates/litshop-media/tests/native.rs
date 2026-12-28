use litshop_media::{MediaOptions, MediaPlayer};
use std::{
    fs,
    process::Command,
    thread,
    time::{Duration, Instant},
};

/// Explicitly silent, synthetic visual test only. No original audio/music
/// generation or third-party media files are involved.
#[test]
#[ignore = "requires actual libmpv 2.x native runtime and ffmpeg (silent visual fixture)"]
fn native_play_pause_seek_and_rgba() {
    let tmp = tempfile::tempdir().unwrap();
    let video = tmp.path().join("silent-test-pattern.mp4");
    let subs = tmp.path().join("caption.srt");
    fs::write(
        &subs,
        "1\n00:00:00,500 --> 00:00:02,500\nSynthetic caption\n\n",
    )
    .unwrap();
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=20:duration=3",
            "-i",
        ])
        .arg(&subs)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "1:s:0",
            "-an",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            "-q:v",
            "4",
            "-c:s",
            "mov_text",
            "-metadata:s:s:0",
            "language=eng",
            "-y",
        ])
        .arg(&video)
        .status()
        .expect("ffmpeg to produce silent visual fixture");
    assert!(status.success());
    let original = fs::read(&video).unwrap();
    let mut p = MediaPlayer::open(
        &video,
        None,
        MediaOptions {
            audio_enabled: false,
            start_paused: true,
            load_timeout: Duration::from_secs(20),
        },
    )
    .expect("real native libmpv SW player");
    let info = p.runtime_api_version();
    assert_eq!(info.0, 2);
    // First decoded frame can arrive after FILE_LOADED, so poll until visible.
    let until = Instant::now() + Duration::from_secs(8);
    let first = loop {
        let s = p.poll().unwrap();
        assert!(s.paused);
        assert!(s.last_error.is_none(), "{s:?}");
        if s.has_video {
            let _ = p.frame_pending();
            let frame = p.render_frame(320, 180).unwrap();
            if frame
                .rgba
                .chunks_exact(4)
                .any(|x| x[0] > 80 || x[1] > 80 || x[2] > 80)
            {
                break frame;
            }
        }
        assert!(Instant::now() < until, "native video frame not decoded");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!((first.width, first.height), (320, 180));
    assert_eq!(first.rgba.len(), 320 * 180 * 4);
    assert!(first.rgba.chunks_exact(4).all(|p| p[3] == 255));
    let info = p.poll().unwrap();
    assert!(!info.has_audio, "fixture is silent; {info:?}");
    assert!(info.duration_seconds.unwrap() > 2.8);
    let tracks = p.tracks().unwrap();
    let subtitle_track = tracks
        .iter()
        .find(|t| t.kind == "sub" && !t.external)
        .expect("embedded subtitle track");
    assert_eq!(subtitle_track.language.as_deref(), Some("eng"));
    p.select_subtitle(Some(subtitle_track.id)).unwrap();
    p.set_subtitles_visible(true).unwrap();
    p.set_volume(44.0).unwrap();
    assert!((p.poll().unwrap().volume - 44.0).abs() < 0.01);
    assert!(p.seek(f64::NAN).is_err());
    p.seek(1.0).unwrap();
    let until = Instant::now() + Duration::from_secs(6);
    let second = loop {
        let s = p.poll().unwrap();
        let frame = p.render_frame(320, 180).unwrap();
        if s.position_seconds.is_some_and(|v| (v - 1.0).abs() < 0.15) && frame.rgba != first.rgba {
            break frame;
        }
        assert!(
            Instant::now() < until,
            "seek did not display a different decoded frame, {s:?}"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_ne!(first.rgba, second.rgba);
    let anchor = p.time_anchor().unwrap();
    assert!(anchor.timestamp_ms >= 850);
    assert!(
        anchor
            .subtitle
            .as_deref()
            .is_some_and(|s| s.contains("Synthetic caption")),
        "{anchor:?}"
    );
    p.play().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let s = p.poll().unwrap();
        let _ = p.render_frame(160, 90).unwrap();
        if s.position_seconds.is_some_and(|t| t > 1.25) {
            break;
        }
        assert!(
            Instant::now() < until,
            "playback timeline failed to advance, {s:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }
    p.pause().unwrap();
    thread::sleep(Duration::from_millis(100));
    let paused = p.poll().unwrap();
    assert!(paused.paused);
    let position = paused.position_seconds.unwrap();
    thread::sleep(Duration::from_millis(150));
    assert!((p.poll().unwrap().position_seconds.unwrap() - position).abs() < 0.15);
    assert!(p.render_frame(100_000, 100_000).is_err());
    assert_eq!(
        fs::read(&video).unwrap(),
        original,
        "native playback must not modify media"
    );
}
