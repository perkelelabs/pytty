# Third-party licenses

Assets PyTTY compiles into its binaries, and the notices their licenses require. Ship this
file with every package (the macOS app bundle, the Windows installer, Linux packages).
Rust crates and libghostty-vt are covered by their own license files.

## Symbols Nerd Font

`crates/pytty-text/fonts/SymbolsNerdFont-Regular.ttf`, compiled into `pytty-text` and used as
a fallback for Nerd Font icons: Symbols Nerd Font 3.5.1 from Nerd Fonts
(https://github.com/ryanoasis/nerd-fonts), unmodified. Nerd Fonts releases the font under the
MIT License, Copyright (c) 2014 Ryan L McIntyre. Its glyphs come from these icon sets, under
their own licenses (as listed by Nerd Fonts' `src/glyphs/README.md` and `license-audit.md`):

| Icon set | Version | Copyright | License |
|---|---|---|---|
| Seti UI and Nerd Fonts originals | 0.8.1 | Copyright (c) 2014 Jesse Weed; Copyright (c) 2014 Ryan L McIntyre | MIT |
| Devicons | 2.17.0 | Copyright (c) 2015 konpa | MIT |
| Font Awesome Free | 6.5.1 | Copyright (c) 2022 Fonticons, Inc. (https://fontawesome.com) | Icons: CC BY 4.0. Font: SIL OFL 1.1, Reserved Font Name "Font Awesome" |
| Font Awesome Extension | 0.0.3 | Copyright (c) 2017 André Luiz Gava | MIT |
| Material Design Icons | 2022-10-06 | Copyright (c) Pictogrammers (https://pictogrammers.com) | Apache License 2.0 |
| Weather Icons | 2.0.10 | Copyright (c) Erik Flowers | SIL OFL 1.1 |
| Octicons | 18.3.0 | Copyright (c) 2023 GitHub Inc. | MIT |
| Codicons | 0.0.45 | Copyright (c) Microsoft Corporation | CC BY 4.0 |
| Font Logos | 1.3.0 | Lukas W. and contributors | The Unlicense (public domain) |
| Pomicons | 1.001 | Copyright (c) 2021 Gabriele Lana | SIL OFL 1.1, Reserved Font Name "Pomicons" |
| Powerline Symbols | 2013 | Copyright 2013 Kim Silkebækken and other contributors | MIT |
| Powerline Extra Symbols | 1.200 | Copyright (c) 2016 Ryan L McIntyre | MIT |
| IEC Power Symbols | 2015-02 | Copyright (c) 2013 Joe Loughry | MIT |
| Hack extra glyphs | | Copyright 2018 Source Foundry Authors | MIT |

**Attribution (CC BY 4.0).** Font Awesome Free icons by Fonticons, Inc. and Codicons by
Microsoft Corporation are licensed under the Creative Commons Attribution 4.0 International
License (https://creativecommons.org/licenses/by/4.0/). Nerd Fonts rescaled them and
re-encoded them as Symbols Nerd Font glyphs; PyTTY scales and positions them to its cell grid
when drawing.

**Reserved Font Names.** The font is distributed as Nerd Fonts names it, Symbols Nerd Font;
the Reserved Font Names "Font Awesome" and "Pomicons" are not used.

## Icons of the agent programs

`crates/pytty-core/icons/agents/`, compiled into `pytty-core` for the agents list: icons from
Lobe Icons 1.107.0 (https://github.com/lobehub/lobe-icons, `@lobehub/icons-static-svg`), with
another size in the file. MIT License, Copyright (c) 2023 LobeHub. `other.svg` is a part of
pytty. The logos are trademarks of their owners; pytty shows them only to name the program that
runs in a pane.

## ConPTY (Windows packages)

`conpty.dll` and `OpenConsole.exe` next to `pytty.exe` in the Windows zip and installer come
unmodified from Microsoft's `Microsoft.Windows.Console.ConPTY` NuGet package (built from
https://github.com/microsoft/terminal; version pinned in `apps/windows/scripts/fetch-conpty.sh`).
MIT License, Copyright (c) Microsoft Corporation.

## tyttyy (rpm, deb, Flatpak and pytty-headless)

`tyttyy` in `/usr/libexec` (`/app/libexec` in the Flatpak, `libexec/` of `pytty-headless`) is a
separate program of Perkele Labs, under the GNU General Public License, version 2 or later, as
PyTTY. Source: https://github.com/perkelelabs/tyttyy, at the commit in `scripts/tyttyy.sh` of
the PyTTY sources.

## Fonts and icons of the web page

The web page ([web.md](web.md)) has these files, unmodified but for `AdwaitaMono-First.ttf`, which
is Adwaita Mono with fewer characters (`apps/web/fonts/subset.sh`):

- `fonts/`: Symbols Nerd Font (above), and Adwaita Mono of GNOME
  (https://gitlab.gnome.org/GNOME/adwaita-fonts), SIL OFL 1.1 (the text below), Copyright (c)
  2016 The Inter Project Authors (https://github.com/rsms/inter); 2015-2025 Renzhi Li (aka.
  Belleve Invis, belleve@typeof.net); 2025 Jamie Gravendeel (https://jamie.garden); 2025 Florian
  Müllner.
- `icons/`: symbolic icons of the Adwaita icon theme of the GNOME Project
  (https://gitlab.gnome.org/GNOME/adwaita-icon-theme), used under CC BY-SA 3.0
  (https://creativecommons.org/licenses/by-sa/3.0/). `chat.svg` is a part of pytty.

## QEMU and Linux in the iPhone app

The iPhone app ([ios.md](ios.md)) has these programs as separate files:

- QEMU (GPL 2.0) and the libraries it needs, among them GLib, libslirp, pixman and GnuTLS (LGPL,
  BSD and MIT licenses), as built by UTM (https://github.com/utmapp/UTM, Apache License 2.0; version
  pinned in `apps/ios/scripts/fetch-qemu.sh`). Sources: the release of UTM and its
  `scripts/build_dependencies.sh`.
- The Linux kernel (GPL 2.0) and BusyBox (GPL 2.0) from Debian. Sources: https://sources.debian.org.
  The rest of the Linux is not in the app: the user makes and downloads it.
- Tailscale, Copyright (c) Tailscale Inc & contributors, BSD 3-Clause License. Source:
  https://github.com/tailscale/tailscale

The program of the app also has these Go modules in it (versions in `apps/ios/tailnet/go.mod`):

- Tailscale and its modules, Copyright (c) 2020 Tailscale Inc & contributors, BSD 3-Clause License
- Go and `golang.org/x`, Copyright 2009 The Go Authors, BSD 3-Clause License
- `wireguard-go`, Copyright (C) 2017-2023 WireGuard LLC, MIT License
- gVisor, `google/btree`, `groupcache`, `go4.org/mem`, `go-proxyproto`: Apache License 2.0
- `fxamacker/cbor`, `x448/float16`, `gaissmai/bart`: MIT License
- `edwards25519`, `ed25519consensus`, `go-json-experiment/json`, `go4.org/netipx`, `klauspost/compress`,
  `creachadair/msync`, `huin/goupnp`: BSD licenses

The app is for the user who builds it. Do not give it to others without the sources of the GPL parts.

## Not shipped

JetBrains Mono (`crates/pytty-text/testdata/fonts`, SIL OFL 1.1, Copyright 2020 The JetBrains
Mono Project Authors) is used by the tests only.

## License texts

### MIT License

Applies with the copyright notices listed above for each MIT-licensed component.

```
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### SIL Open Font License 1.1

Applies with the copyright notices and Reserved Font Names listed above for Font Awesome Free
(font), Weather Icons and Pomicons.

```
-----------------------------------------------------------
SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007
-----------------------------------------------------------

PREAMBLE
The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font creation
efforts of academic and linguistic communities, and to provide a free and
open framework in which fonts may be shared and improved in partnership
with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded, 
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply
to any document created using the fonts or their derivatives.

DEFINITIONS
"Font Software" refers to the set of files released by the Copyright
Holder(s) under this license and clearly marked as such. This may
include source files, build scripts and documentation.

"Reserved Font Name" refers to any names specified as such after the
copyright statement(s).

"Original Version" refers to the collection of Font Software components as
distributed by the Copyright Holder(s).

"Modified Version" refers to any derivative made by adding to, deleting,
or substituting -- in part or in whole -- any of the components of the
Original Version, by changing formats or by porting the Font Software to a
new environment.

"Author" refers to any designer, engineer, programmer, technical
writer or other person who contributed to the Font Software.

PERMISSION & CONDITIONS
Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed, modify,
redistribute, and sell modified and unmodified copies of the Font
Software, subject to the following conditions:

1) Neither the Font Software nor any of its individual components,
in Original or Modified Versions, may be sold by itself.

2) Original or Modified Versions of the Font Software may be bundled,
redistributed and/or sold with any software, provided that each copy
contains the above copyright notice and this license. These can be
included either as stand-alone text files, human-readable headers or
in the appropriate machine-readable metadata fields within text or
binary files as long as those fields can be easily viewed by the user.

3) No Modified Version of the Font Software may use the Reserved Font
Name(s) unless explicit written permission is granted by the corresponding
Copyright Holder. This restriction only applies to the primary font name as
presented to the users.

4) The name(s) of the Copyright Holder(s) or the Author(s) of the Font
Software shall not be used to promote, endorse or advertise any
Modified Version, except to acknowledge the contribution(s) of the
Copyright Holder(s) and the Author(s) or with their explicit written
permission.

5) The Font Software, modified or unmodified, in part or in whole,
must be distributed entirely under this license, and must not be
distributed under any other license. The requirement for fonts to
remain under this license does not apply to any document created
using the Font Software.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, OR CONSEQUENTIAL
DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM
OTHER DEALINGS IN THE FONT SOFTWARE.
```

### Apache License 2.0

Applies to Material Design Icons.

```
                                 Apache License
                           Version 2.0, January 2004
                        http://www.apache.org/licenses/

   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

   1. Definitions.

      "License" shall mean the terms and conditions for use, reproduction,
      and distribution as defined by Sections 1 through 9 of this document.

      "Licensor" shall mean the copyright owner or entity authorized by
      the copyright owner that is granting the License.

      "Legal Entity" shall mean the union of the acting entity and all
      other entities that control, are controlled by, or are under common
      control with that entity. For the purposes of this definition,
      "control" means (i) the power, direct or indirect, to cause the
      direction or management of such entity, whether by contract or
      otherwise, or (ii) ownership of fifty percent (50%) or more of the
      outstanding shares, or (iii) beneficial ownership of such entity.

      "You" (or "Your") shall mean an individual or Legal Entity
      exercising permissions granted by this License.

      "Source" form shall mean the preferred form for making modifications,
      including but not limited to software source code, documentation
      source, and configuration files.

      "Object" form shall mean any form resulting from mechanical
      transformation or translation of a Source form, including but
      not limited to compiled object code, generated documentation,
      and conversions to other media types.

      "Work" shall mean the work of authorship, whether in Source or
      Object form, made available under the License, as indicated by a
      copyright notice that is included in or attached to the work
      (an example is provided in the Appendix below).

      "Derivative Works" shall mean any work, whether in Source or Object
      form, that is based on (or derived from) the Work and for which the
      editorial revisions, annotations, elaborations, or other modifications
      represent, as a whole, an original work of authorship. For the purposes
      of this License, Derivative Works shall not include works that remain
      separable from, or merely link (or bind by name) to the interfaces of,
      the Work and Derivative Works thereof.

      "Contribution" shall mean any work of authorship, including
      the original version of the Work and any modifications or additions
      to that Work or Derivative Works thereof, that is intentionally
      submitted to Licensor for inclusion in the Work by the copyright owner
      or by an individual or Legal Entity authorized to submit on behalf of
      the copyright owner. For the purposes of this definition, "submitted"
      means any form of electronic, verbal, or written communication sent
      to the Licensor or its representatives, including but not limited to
      communication on electronic mailing lists, source code control systems,
      and issue tracking systems that are managed by, or on behalf of, the
      Licensor for the purpose of discussing and improving the Work, but
      excluding communication that is conspicuously marked or otherwise
      designated in writing by the copyright owner as "Not a Contribution."

      "Contributor" shall mean Licensor and any individual or Legal Entity
      on behalf of whom a Contribution has been received by Licensor and
      subsequently incorporated within the Work.

   2. Grant of Copyright License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      copyright license to reproduce, prepare Derivative Works of,
      publicly display, publicly perform, sublicense, and distribute the
      Work and such Derivative Works in Source or Object form.

   3. Grant of Patent License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      (except as stated in this section) patent license to make, have made,
      use, offer to sell, sell, import, and otherwise transfer the Work,
      where such license applies only to those patent claims licensable
      by such Contributor that are necessarily infringed by their
      Contribution(s) alone or by combination of their Contribution(s)
      with the Work to which such Contribution(s) was submitted. If You
      institute patent litigation against any entity (including a
      cross-claim or counterclaim in a lawsuit) alleging that the Work
      or a Contribution incorporated within the Work constitutes direct
      or contributory patent infringement, then any patent licenses
      granted to You under this License for that Work shall terminate
      as of the date such litigation is filed.

   4. Redistribution. You may reproduce and distribute copies of the
      Work or Derivative Works thereof in any medium, with or without
      modifications, and in Source or Object form, provided that You
      meet the following conditions:

      (a) You must give any other recipients of the Work or
          Derivative Works a copy of this License; and

      (b) You must cause any modified files to carry prominent notices
          stating that You changed the files; and

      (c) You must retain, in the Source form of any Derivative Works
          that You distribute, all copyright, patent, trademark, and
          attribution notices from the Source form of the Work,
          excluding those notices that do not pertain to any part of
          the Derivative Works; and

      (d) If the Work includes a "NOTICE" text file as part of its
          distribution, then any Derivative Works that You distribute must
          include a readable copy of the attribution notices contained
          within such NOTICE file, excluding those notices that do not
          pertain to any part of the Derivative Works, in at least one
          of the following places: within a NOTICE text file distributed
          as part of the Derivative Works; within the Source form or
          documentation, if provided along with the Derivative Works; or,
          within a display generated by the Derivative Works, if and
          wherever such third-party notices normally appear. The contents
          of the NOTICE file are for informational purposes only and
          do not modify the License. You may add Your own attribution
          notices within Derivative Works that You distribute, alongside
          or as an addendum to the NOTICE text from the Work, provided
          that such additional attribution notices cannot be construed
          as modifying the License.

      You may add Your own copyright statement to Your modifications and
      may provide additional or different license terms and conditions
      for use, reproduction, or distribution of Your modifications, or
      for any such Derivative Works as a whole, provided Your use,
      reproduction, and distribution of the Work otherwise complies with
      the conditions stated in this License.

   5. Submission of Contributions. Unless You explicitly state otherwise,
      any Contribution intentionally submitted for inclusion in the Work
      by You to the Licensor shall be under the terms and conditions of
      this License, without any additional terms or conditions.
      Notwithstanding the above, nothing herein shall supersede or modify
      the terms of any separate license agreement you may have executed
      with Licensor regarding such Contributions.

   6. Trademarks. This License does not grant permission to use the trade
      names, trademarks, service marks, or product names of the Licensor,
      except as required for reasonable and customary use in describing the
      origin of the Work and reproducing the content of the NOTICE file.

   7. Disclaimer of Warranty. Unless required by applicable law or
      agreed to in writing, Licensor provides the Work (and each
      Contributor provides its Contributions) on an "AS IS" BASIS,
      WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or
      implied, including, without limitation, any warranties or conditions
      of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A
      PARTICULAR PURPOSE. You are solely responsible for determining the
      appropriateness of using or redistributing the Work and assume any
      risks associated with Your exercise of permissions under this License.

   8. Limitation of Liability. In no event and under no legal theory,
      whether in tort (including negligence), contract, or otherwise,
      unless required by applicable law (such as deliberate and grossly
      negligent acts) or agreed to in writing, shall any Contributor be
      liable to You for damages, including any direct, indirect, special,
      incidental, or consequential damages of any character arising as a
      result of this License or out of the use or inability to use the
      Work (including but not limited to damages for loss of goodwill,
      work stoppage, computer failure or malfunction, or any and all
      other commercial damages or losses), even if such Contributor
      has been advised of the possibility of such damages.

   9. Accepting Warranty or Additional Liability. While redistributing
      the Work or Derivative Works thereof, You may choose to offer,
      and charge a fee for, acceptance of support, warranty, indemnity,
      or other liability obligations and/or rights consistent with this
      License. However, in accepting such obligations, You may act only
      on Your own behalf and on Your sole responsibility, not on behalf
      of any other Contributor, and only if You agree to indemnify,
      defend, and hold each Contributor harmless for any liability
      incurred by, or claims asserted against, such Contributor by reason
      of your accepting any such warranty or additional liability.

   END OF TERMS AND CONDITIONS
```

### Creative Commons Attribution 4.0 International

Applies to the Font Awesome Free icons and Codicons, attributed above. The license:
https://creativecommons.org/licenses/by/4.0/legalcode

### The Unlicense

Applies to Font Logos.

```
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

For more information, please refer to <http://unlicense.org>
```
