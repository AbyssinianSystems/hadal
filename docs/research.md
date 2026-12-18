# Research summary: Adobe tools vs open source

Condensed from the research sheet (https://claude.ai/artifact/6aiBmj753s4F9BfCAd2yZz), gathered 2026-12-13 from G2, Capterra, TechRadar and comparison sites. Paraphrased. Rows marked thin had little review data.

| Adobe tool | Open source counterpart | What users praise in the open source tool | What they complain about |
| --- | --- | --- | --- |
| Photoshop | GIMP | Free, scriptable, cross-platform | Destructive editing by default, weaker print and pro workflows |
| Illustrator | Inkscape | Free, beginner friendly | Missing features, crashes, long-lagging CMYK and spot colour support |
| InDesign | Scribus | CMYK, colour management, print-ready PDF | Can't open other DTP formats, clunky UI |
| Lightroom Classic | darktable | Fine RAW control, catalog, Lua scripting | Steep curve, confusing modules, no AI masking or sync, new cameras lag |
| Fresco | Krita | Brushes, animation, pen pressure | Dated UI, slow in places |
| Premiere Pro | Kdenlive | Unlimited tracks, proxies, multicam | Stability, fewer colour and automation tools |
| After Effects | Blender, Natron | Blender: 3D plus compositor. Natron: node-based | Steep curves; Natron laggy and slow-moving |
| Audition | Audacity, Ardour | Free, easy, noise reduction | Audacity mostly destructive, no MIDI |
| Media Encoder | HandBrake, FFmpeg | Light, strong H.264/H.265, batch queue | Little automation in HandBrake alone |
| Animate | Synfig, OpenToonz, Pencil2D | Vector tweening, studio-proven OpenToonz | Hard to learn, complex |
| Character Animator | Blender + Rhubarb + OpenSeeFace (thin) | Free, scriptable | No direct equivalent; DIY pipeline |
| Acrobat Pro | Stirling-PDF, OCRmyPDF, PDFsam | Self-hosted, 30 to 50+ operations, private | No click-and-type editing, basic OCR, Java RAM use |
| InCopy | Scribus + LibreOffice Writer (thin) | Free, track changes in Writer | No true linked-layout equivalent |
| FrameMaker | LaTeX, Sphinx, Asciidoctor, DocBook | Version-control friendly, scales | No WYSIWYG, markup overhead |
| Dreamweaver | VS Code, Bluefish | Fast, huge extension ecosystem | Extension issues, RAM use, no visual design view |
| Adobe XD | Penpot | Open source, self-hostable, SVG/CSS native | Smaller ecosystem |
| Substance 3D Painter | ArmorPaint, Blender (thin) | Multi-map painting, light | Paid binaries, fewer smart materials |
| Substance 3D Designer | Material Maker, Blender nodes (thin) | Free, GPU nodes, engine export | Smaller library |
| Dimension | Blender | Full 3D pipeline, free | Steep curve, intimidating UI |
| Bridge | digiKam | RAW, tags, XMP, batch tools | Overwhelming, heavy on huge libraries |
| Adobe Fonts | Google Fonts, Fontsource, FontForge | Free, no licence lapse | Less distinctive catalog |
| Adobe Express | Penpot, Inkscape templates (thin) | Free, full control | No comparable template library or one-click resize |
| Firefly | ComfyUI, InvokeAI, Krita AI Diffusion | Local, free, huge model ecosystem | GPU and setup needed, ComfyUI very steep, model licences vary |

Lesson for this suite: the open source tools lose mostly on consistency (each feels different), learning curve and missing pro workflow polish, not raw capability. The shared shell, one feel contract and automation layer target exactly that gap.
