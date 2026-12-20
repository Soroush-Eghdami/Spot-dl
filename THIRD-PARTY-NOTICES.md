# Third-party notices

SpotifyDL's own source code is licensed under the MIT License in `LICENSE`.
The release bundles the following third-party executables as Tauri sidecars.

## yt-dlp

- Project: https://github.com/yt-dlp/yt-dlp
- License: **Unlicense** (public domain dedication)
- The `yt-dlp.exe` sidecar is downloaded from the official GitHub releases by
  `scripts/fetch-ytdlp.ps1`.

```text
This is free and unencumbered software released into the public domain.

Anyone is free to copy, modify, publish, use, compile, sell, or
distribute this software, either in source code form or as a compiled
binary, for any purpose, commercial or non-commercial, and by any
means.

In jurisdictions that recognize copyright laws, the author or authors
of this software dedicate any and all copyright interest in the
software to the public domain. We make this dedication for the benefit
of the public at large and to the detriment of our heirs and
successors. We intend this dedication to be an overt act of
relinquishment in perpetuity of all present and future rights to this
software under copyright law.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS BE LIABLE FOR ANY CLAIM, DAMAGES OR
OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
OTHER DEALINGS IN THE SOFTWARE.

For more information, please refer to <https://unlicense.org>
```

## FFmpeg

- Project: https://ffmpeg.org
- Source code: https://ffmpeg.org/download.html and
  https://github.com/FFmpeg/FFmpeg
- Windows builds and build scripts: https://www.gyan.dev/ffmpeg/builds/
  (scripts at https://github.com/GyanD/codexffmpeg)
- Version: Windows releases bundle the full GPLv3 build from gyan.dev
  (`ffmpeg-release-full.7z`; the release workflow downloads the current build,
  while local packaging here used `8.0.1-full_build-www.gyan.dev`).
- License: **GNU General Public License v3** for these full builds (all builds
  on gyan.dev are GPLv3; other FFmpeg builds may be LGPL — check the license of
  the binary you redistribute). The full GPL v3 text is included at
  `licenses/FFmpeg-GPL-3.0.txt` and ships with the app.
- Corresponding source for the version you received is available from the
  FFmpeg project and the gyan.dev build archive linked above; redistributors
  must keep the license, notices and source offer with the binary.

FFmpeg is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR
A PARTICULAR PURPOSE. See the GNU General Public License for more details.
