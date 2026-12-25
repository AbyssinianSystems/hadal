//! An app with one document open, driven by a pointer. The same code runs inside hadal and in the
//! app's own program, so the two differ in nothing but the messages between.

use abyss_hadal_core::{App, Config, Invocation, Pyramid, Shell, Value};
use abyss_hadal_port_image_host::ImageHost;
use abyss_hadal_port_raster::{
    BlendMode, ColorSpace, Content, Depth, DocSpec, Graph, Layer, LayerId, Plane, RasterClient, RasterDoc, TILE, tile_grid, tiles_under,
};
use abyss_hadal_stub::StubApp;
use abyss_hadal_tyrian::Tyrian;
use brush_model::{Brush, Point, Setting, Setup};
use gpu_canvas::TileKey;
use port_harness::manifest::LoadedManifest;
use port_harness::runtime::SharedRuntime;
use port_harness::supervisor::Launch;
use std::path::PathBuf;
use std::sync::Arc;

pub type Tile = ((u32, u32), Arc<[u8]>);

/// What a drag changed.
pub enum Change {
    Tiles(Vec<Tile>),
    /// The shell's own picture, and which of its tiles are new. Inside hadal nothing is copied.
    Picture(Arc<Pyramid>, Vec<(u32, u32)>),
}

impl Change {
    pub fn tiles(&self) -> Vec<((u32, u32), &[u8])> {
        match self {
            Change::Tiles(t) => t.iter().map(|(at, px)| (*at, &px[..])).collect(),
            Change::Picture(p, at) => at.iter().map(|&(x, y)| ((x, y), p.tile(TileKey { level: 0, x, y }))).collect(),
        }
    }
}

pub trait Session {
    fn size(&self) -> (u32, u32);
    /// The process its engine runs in.
    fn engine(&self) -> Option<u32>;
    /// The whole picture.
    fn all(&mut self) -> Result<Change, String>;
    /// The pointer is at `x`, `y`, each 0 to 1 over the canvas. Returns the tiles that changed.
    fn drag(&mut self, x: f32, y: f32, pressure: f32) -> Result<Change, String>;
}

/// The canvas of the raster sessions.
pub const CANVAS: (u32, u32) = (3840, 2160);

pub const KINDS: [&str; 3] = ["tyrian", "paint", "stub"];

pub fn open(kind: &str) -> Result<Box<dyn Session>, String> {
    Ok(match kind {
        "tyrian" => Box::new(Commands::tyrian()?),
        "stub" => Box::new(Commands::stub()?),
        "paint" => Box::new(Paint::new()?),
        other => return Err(format!("no app {other:?}")),
    })
}

/// Where the program `pid` keeps its open documents. Hadal deletes it, as an app may be killed.
pub fn folder(pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("app-process-{pid}"))
}

const ADAPTERS: [(&str, &[u8]); 3] = [
    ("spike-raster.toml", include_bytes!("../../../crates/abyss-hadal-adapter-raster/raster.toml")),
    ("spike-image.toml", include_bytes!("../../../crates/abyss-hadal-adapter-image/image.toml")),
    ("spike-stub.toml", include_bytes!("../../../crates/abyss-hadal-adapter-stub/stub.toml")),
];

/// Next to this program, where the adapters are too.
pub fn beside(name: &str) -> PathBuf {
    std::env::current_exe().expect("this program has a path").with_file_name(name)
}

/// Hadal writes the engines' manifests before it starts an app, which only reads them.
pub fn write_manifests() {
    for (name, bytes) in ADAPTERS {
        std::fs::write(beside(name), bytes).expect("manifest");
    }
}

/// An app crate behind the shell core, driven by its own commands.
struct Commands {
    shell: Shell,
    port: &'static str,
    command: fn(f32) -> Invocation,
    shown: Option<Arc<Pyramid>>,
}

impl Commands {
    /// Four fills over a blank canvas. A drag sets the opacity of the third, so it changes every tile.
    fn tyrian() -> Result<Commands, String> {
        let images = Arc::new(ImageHost::from_manifest(beside("spike-image.toml")));
        let tyrian = Tyrian::new(abyss_hadal_tyrian::EngineLaunch::Manifest(beside("spike-raster.toml")), images);
        let mut start =
            vec![Invocation::new("tyrian.new").arg("width", Value::Int(CANVAS.0.into())).arg("height", Value::Int(CANVAS.1.into()))];
        for color in ["#204060", "#C0602080", "#20A06080", "#8040C040"] {
            start.push(Invocation::new("tyrian.add_fill_layer").arg("color", Value::Text(color.into())));
        }
        Commands::start(Box::new(tyrian), "raster", start, |x| {
            let opacity = Value::Float(f64::from(x.clamp(0.0, 1.0)));
            Invocation::new("tyrian.set_layer_opacity").arg("layer", Value::Int(3)).arg("opacity", opacity)
        })
    }

    /// The sample photo. A drag sets its tint.
    fn stub() -> Result<Commands, String> {
        let app = StubApp::new(abyss_hadal_stub::EngineLaunch::Manifest(beside("spike-stub.toml")));
        let photo = folder(std::process::id()).join("photo.hstb");
        std::fs::create_dir_all(folder(std::process::id())).map_err(|e| e.to_string())?;
        std::fs::write(&photo, include_bytes!("../../../examples/stub/photo.hstb")).map_err(|e| e.to_string())?;
        let open = Invocation::new("file.open").arg("path", Value::Text(photo.display().to_string()));
        Commands::start(Box::new(app), "stub", vec![open], |x| {
            let v = (x.clamp(0.0, 1.0) * 255.0) as u8;
            Invocation::new("stub.set_tint").arg("color", Value::Text(format!("#{v:02X}80{:02X}", 255 - v)))
        })
    }

    fn start(app: Box<dyn App>, port: &'static str, first: Vec<Invocation>, command: fn(f32) -> Invocation) -> Result<Commands, String> {
        let (mut shell, warning) = Shell::new(Config { documents_dir: Some(folder(std::process::id())), ..Config::default() }, vec![app]);
        if let Some(w) = warning {
            return Err(w);
        }
        for inv in first {
            shell.run(&inv).map_err(|e| format!("{}: {e}", inv.id))?;
        }
        Ok(Commands { shell, port, command, shown: None })
    }

    fn changed(&mut self) -> Result<Change, String> {
        let image = self.shell.active_doc().and_then(|d| d.image()).ok_or("no picture")?;
        let now = image.pyramid.clone();
        let before = self.shown.replace(now.clone());
        // Tiles nobody wrote are shared with the picture before.
        let same = |b: &Pyramid, key| std::ptr::eq(b.tile(key), now.tile(key));
        let new = grid((now.width, now.height)).filter(|&(x, y)| before.as_ref().is_none_or(|b| !same(b, TileKey { level: 0, x, y })));
        let new = new.collect();
        Ok(Change::Picture(now, new))
    }
}

impl Session for Commands {
    fn size(&self) -> (u32, u32) {
        let image = self.shell.active_doc().and_then(|d| d.image()).expect("opened");
        (image.pyramid.width, image.pyramid.height)
    }

    fn engine(&self) -> Option<u32> {
        self.shell.engine_pid(self.port)
    }

    fn all(&mut self) -> Result<Change, String> {
        self.shown = None;
        self.changed()
    }

    fn drag(&mut self, x: f32, _: f32, _: f32) -> Result<Change, String> {
        self.shell.run(&(self.command)(x)).map_err(|e| e.to_string())?;
        self.changed()
    }
}

/// A brush stroke on the middle one of five painted layers, through the raster port. Tyrian does not
/// paint yet (#266), so this makes the calls it will.
struct Paint {
    rt: SharedRuntime,
    client: RasterClient,
    doc: RasterDoc,
    started: std::time::Instant,
}

impl Paint {
    fn new() -> Result<Paint, String> {
        let rt = SharedRuntime::get().map_err(|e| e.to_string())?;
        let manifest = LoadedManifest::load(&beside("spike-raster.toml"))?;
        let (client, doc) = rt
            .block_on(async {
                let client = RasterClient::start(Launch::Process(Box::new(manifest))).await?;
                let modes = [BlendMode::Normal, BlendMode::Normal, BlendMode::Screen, BlendMode::Overlay, BlendMode::Normal];
                let layer = |n: usize| Layer { blend: modes[n], ..Layer::new(LayerId(n as u64 + 1), Content::pixels([0, 0])) };
                let spec = DocSpec { width: CANVAS.0, height: CANVAS.1, depth: Depth::U8, color_space: ColorSpace::Srgb };
                let mut doc = client.create(spec, Graph { layers: (0..5).map(layer).collect() }).await?;
                for n in 0..5 {
                    let tiles = grid(CANVAS).map(|(x, y)| ((x as i32, y as i32), Some(picture(n, x, y)))).collect();
                    client.write_tiles(&mut doc, LayerId(u64::from(n) + 1), Plane::Pixels, tiles).await?;
                }
                let brush = Brush { color: [0.8, 0.3, 0.1], ..Brush::default().with(Setting::Size, 60.0).with(Setting::Flow, 0.5) };
                client.begin_stroke(&mut doc, LayerId(3), Plane::Pixels, Setup { brush, ..Setup::default() }, [None, None, None]).await?;
                Ok((client, doc))
            })
            .map_err(|e: port_harness::PortError| e.to_string())?;
        Ok(Paint { rt, client, doc, started: std::time::Instant::now() })
    }
}

impl Session for Paint {
    fn size(&self) -> (u32, u32) {
        CANVAS
    }

    fn engine(&self) -> Option<u32> {
        self.client.client.pid()
    }

    fn all(&mut self) -> Result<Change, String> {
        let tiles: Vec<_> = grid(CANVAS).collect();
        self.rt.block_on(self.client.render(&mut self.doc, 0, &tiles)).map(Change::Tiles).map_err(|e| e.to_string())
    }

    fn drag(&mut self, x: f32, y: f32, pressure: f32) -> Result<Change, String> {
        let time = self.started.elapsed().as_secs_f32() * 1000.0;
        let point = Point { pressure, ..Point::new(x * CANVAS.0 as f32, y * CANVAS.1 as f32, time) };
        let (client, doc) = (&self.client, &mut self.doc);
        self.rt
            .block_on(async {
                let dirty = client.add_points(doc, &[point]).await?;
                let tiles: Vec<_> = tiles_under(CANVAS, 0, &dirty).into_iter().collect();
                client.render(doc, 0, &tiles).await
            })
            .map(Change::Tiles)
            .map_err(|e| e.to_string())
    }
}

fn grid(size: (u32, u32)) -> impl Iterator<Item = (u32, u32)> {
    let (cols, rows) = tile_grid(size, 0);
    (0..rows).flat_map(move |y| (0..cols).map(move |x| (x, y)))
}

/// Gradients, see-through on every layer but the first.
fn picture(n: u32, tx: u32, ty: u32) -> Arc<[u8]> {
    let px = |i: u32| {
        let (x, y) = (tx * TILE + i % TILE, ty * TILE + i / TILE);
        let shade = (x / 16 + y / 8 * (n + 1)) as u8;
        [shade, shade.wrapping_add(80), 255 - shade, if n == 0 { 255 } else { (x / 12) as u8 }]
    };
    (0..TILE * TILE).flat_map(px).collect()
}
