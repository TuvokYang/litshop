# Capture and send audio

Litshop captures audio from a local microphone and inserts the completed
recording as an audio draft. Stop completes capture; Cancel discards it. Audio
is not uploaded or transcribed automatically. Review the draft and explicitly
send to a provider whose ACP connection actually advertises audio support.

The capture limit is 60 seconds (16 kHz, mono, signed 16-bit PCM WAV), within the
ACP attachment budget. Windows uses system WinMM. Linux uses the installed
system PulseAudio client with the user's local PulseAudio/PipeWire socket only.
If no device/backend is available, the application reports that condition and
a local WAV attachment is the alternative. macOS microphone capture is currently
unavailable; choose a WAV file instead.

No FFmpeg, Whisper model, cloud API key or separate local transcription
configuration is required. Model-specific audio interpretation and optional ASR
are provider responsibilities, not a claim that every audio-capable provider
offers a transcription API. No commercial model is called by the capture module.

Windows microphone permission and physical sound-device tests still require
the respective native OS environments. The Linux bounded pipe test uses
synthetic PCM rather than a physical microphone.
