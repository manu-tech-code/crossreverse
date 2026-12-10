# Third-party software in CrossReverse.app

CrossReverse's own code is available under MIT or Apache-2.0 (see `LICENSE-MIT`
and `LICENSE-APACHE`). The app bundle also ships these programs, each under its
own licence:

| Component | Licence | Where |
|---|---|---|
| Wine (Gcenx macOS build) and the libraries it bundles (MoltenVK, SDL2, GStreamer, GnuTLS, ICU and others) | LGPL-2.1+ and other licences, see each library | `Contents/Resources/runtimes/` |
| DXVK (macOS build, v1.10.3, by Gcenx) | zlib | `Contents/Resources/components/dxvk`, text in `Contents/Resources/licenses/DXVK-LICENSE.txt` |
| DXMT | LGPL-2.1+ | `Contents/Resources/components/dxmt`, text in `Contents/Resources/licenses/DXMT-LICENSE.txt` |

Wine and DXMT are free software: you can replace the copies inside the app with
your own builds (`crossreverse runtime add` and `crossreverse component add`).
Source code for Wine is at https://gitlab.winehq.org/wine/wine and for DXMT at
https://github.com/3Shain/dxmt.

Apple's Game Porting Toolkit and D3DMetal are not included; CrossReverse only
uses a copy you install yourself.
