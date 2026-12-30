# Local dictation

Litshop's Agent composer supports an optional offline microphone adapter. No
audio or transcript is uploaded by this adapter. A click starts capture, Stop
transcribes, and Cancel discards the result. Recognized text appears in the
composer for review; it is never sent automatically. There is a two-minute
capture limit and a five-minute local transcription deadline.

## Configure the local components

Install platform-native FFmpeg with its audio input backend, and the official
[whisper.cpp CLI](https://github.com/ggml-org/whisper.cpp). Obtain a multilingual
GGML Whisper model locally (for example, base or small). No package, executable,
or model is downloaded or run automatically. Only configure executables you
trust. The adapter deliberately does not search PATH for them.

Click the microphone in Litshop to open its local setup dialog if not configured.
Choose each existing executable and the model with Browse, or type its absolute
path. Save validates the paths without starting a recorder. Click microphone
again to record. The configuration is stored separately from the literature
library on this device.

Environment variables below are optional seed values for installations without
a saved local voice configuration:

| Environment variable | Value |
| --- | --- |
| LITSHOP_VOICE_FFMPEG | Native FFmpeg executable |
| LITSHOP_VOICE_WHISPER | Native whisper-cli executable |
| LITSHOP_VOICE_MODEL | Local Whisper GGML model file |
| LITSHOP_VOICE_MIC | Windows: exact DirectShow microphone name; macOS: AVFoundation audio index; Linux: ignored (default PulseAudio/PipeWire source) |

Allow microphone access in OS privacy settings. To list devices from your
trusted FFmpeg executable beforehand:

* Windows: `ffmpeg -list_devices true -f dshow -i dummy`
* macOS: `ffmpeg -f avfoundation -list_devices true -i ""`
* Linux: `pactl list sources short`

The above discovery commands are documentation, not background app actions.
Use the executable at the configured path and quote paths containing spaces.
Windows and macOS native microphone capture must still be validated on actual
devices; the Linux process pipeline has been validated using generated audio
and a synthetic local transcription fixture, not commercial speech services.
In an installation without a configured local model or executable, voice input
reports the missing component rather than pretending to transcribe.

References: [FFmpeg audio devices](https://ffmpeg.org/ffmpeg-devices.html),
[whisper.cpp CLI flags](https://github.com/ggml-org/whisper.cpp/blob/master/examples/cli/README.md).
