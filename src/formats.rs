//! The file formats Filescape knows: one table that says what each is and how it's previewed.
//!
//! Everything that asks "what kind of file is this?" for previews and thumbnails comes here,
//! so a format is added in one place. A file is known by its extension first; when the
//! extension is missing or unknown, its first bytes are checked against the signatures of the
//! formats that have one ([`sniff`]).
//!
//! An entry here means Filescape can actually show the format (see `docs/design/
//! filescape-previews.md`): extensions are never listed ahead of the preview that handles them.

use std::collections::HashMap;
use std::sync::OnceLock;

/// How a format is previewed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    /// Decoded here (the `image` crate).
    Picture,
    /// Linear-light pictures, shown through the sRGB curve.
    LinearPicture,
    /// Text, code and markup, read as text.
    Text,
    /// Vector drawings, drawn here (resvg), with their source a click away.
    Drawing,
    /// Fonts: a specimen drawn in the font.
    Font,
    /// Camera RAW: the JPEG preview the camera stores in the file.
    Raw,
    /// Photoshop documents: the flattened picture saved with them.
    Photoshop,
    /// Spreadsheets: their cells' saved values.
    Spreadsheet,
    /// Pictures only the system can decode (HEIC, AVIF: patent-encumbered or C decoders).
    SystemPicture,
    /// A picture and playback from the system's decoders.
    Video,
    /// Playback and a waveform from the system's decoders.
    Audio,
    /// A picture of the first page from the system.
    Pdf,
    /// Word, PowerPoint, OpenDocument and EPUB files, read and formatted here.
    Document,
    /// MIDI music: a piano roll drawn here.
    Midi,
    /// SQLite databases: their tables, read-only.
    Database,
    /// 3D models, drawn here to turn about.
    Model,
    /// Colour profiles (ICC) and palettes: the gamut and tone curves drawn, or the swatches.
    Colour,
    /// Gaussian splat scenes: drawn on the graphics chip to turn about, with what's in them.
    Splat,
    /// Maps (GeoJSON, GPX, KML): their shapes drawn here, with no map tiles fetched.
    Map,
    /// CAD: DXF drawn here; DWG, STEP and IGES described from what they say about themselves.
    Cad,
    /// Apps' own formats (iWork, Sketch, Blender…): the picture they save inside, and details.
    Saved,
    /// DICOM and FITS: scientific pictures, decoded here.
    Science,
    /// Colour look-up tables (Apple Core Image .scube): a test picture before and after.
    ColourLut,
    /// Disk images: a disc's files listed, a virtual disk's size and partitions (read-only).
    DiskImage,
    /// Instruments, tunings and haptics (SFZ, Scala, AHAP): a key map or chart with a table.
    Music,
    /// GPU textures (DDS, KTX, ASTC, PVR) and Apple icons: the largest picture, decoded here.
    Texture,
    /// Arrays and tables of numbers (NumPy, MATLAB, netCDF, ARFF): drawn as a line or heat map.
    Numbers,
    /// Programs and libraries (Mach-O, ELF, Windows DLLs, WebAssembly, .asar): what they're built
    /// for and use, read from their headers without running anything.
    Program,
    /// AI model files (GGUF, safetensors, ONNX, Core ML): details, metadata and tensors, without
    /// loading the weights.
    AiModel,
    /// USD scenes in a package or binary (.usdz, .usdc): the package's files and its scene tree.
    Scene,
}

/// One format.
#[derive(Debug)]
pub struct Format {
    /// Short name, used in code to single out a format ("docx", "svg").
    pub id: &'static str,
    /// What people call it, for the Supported formats page.
    pub name: &'static str,
    pub category: Category,
    /// Lower-case extensions, without the dot.
    pub exts: &'static [&'static str],
}

impl Format {
    /// The entry with this id. Panics on a typo, which the tests catch.
    pub fn get(id: &str) -> &'static Format {
        FORMATS.iter().find(|f| f.id == id).unwrap_or_else(|| panic!("no format {id}"))
    }
}

impl Format {
    /// What its preview shows, and what reads it: for the Supported formats page.
    pub fn about(&self) -> (&'static str, &'static str) {
        match self.id {
            "markdown" => ("Formatted text, with the source a click away", "Filescape"),
            "text" => ("The text, in syntax colours for code (about 200 languages)", "Filescape (syntect, two-face)"),
            "shader" => ("The source in syntax colours, and what it is: language, stage, parameters, includes, what it needs to run and whether it runs on its own, checked for problems (GLSL and WGSL); drawn in 2D or on a shader ball only when you click **Render Shader**", "Filescape (syntect, two-face, naga, wgpu)"),
            "shaderbin" => ("What its header says: kind, version, entry points and functions. Never run", "Filescape"),
            "aep" => ("The version that saved it, its compositions and the footage files it uses, marking any missing", "craft-aep"),
            "cad" => ("DWG: the drawing (lines, curves and blocks; text isn't drawn). STEP and IGES: the program that made it, units, author and parts (not drawn)", "Filescape (craft-dwg with acadrust for DWG)"),
            "paint" => ("The picture the app saved inside the file, with its size, colours and layers", "Filescape"),
            "layered" => ("The picture, drawn from its layers, with its size, colours and layers", "craft-xcf, craft-pdn"),
            "craft" => ("The picture the app saved inside the file, with its pages, layers, size, length and the version that saved it", "Filescape (craft-doc)"),
            "csv" => ("A table, with column names from the first row", "Filescape (csv)"),
            "sheet" => ("Each sheet's cells, as last saved; on map tiles, a sheet at a time", "calamine"),
            "docx" | "odt" => ("Formatted text: headings, lists, tables", "Filescape"),
            "pptx" | "odp" => ("Each slide's title and points; on map tiles, a slide at a time", "Filescape"),
            "epub" => ("Chapters, formatted; the cover in Icons view", "Filescape"),
            "mail" => ("Sender, recipients, date, the text (HTML as plain text, nothing loaded) and a list of attachments", "Filescape"),
            "mbox" => ("A list of the messages: date, sender and subject", "Filescape"),
            "vcard" => ("A contact card, or a list of contacts", "Filescape"),
            "ical" => ("An event's time, place and details, or a list of events and to-dos", "Filescape"),
            "tiff" => ("The picture; channels one by one; on map tiles, each page of a multi-page TIFF", "image, tiff"),
            "jxl" => ("The picture; channels one by one", "jxl-oxide"),
            "jp2" => ("The picture; channels one by one", "hayro-jpeg2000"),
            "dxf" => ("The drawing (lines, curves and blocks; text isn't drawn), with its units, layers and size", "Filescape"),
            "swiftmodule" => ("Platform, deployment target, architectures, Swift version and size per architecture; the API as a searchable outline and the interface as Swift (a prebuilt module's from the SDK)", "Filescape"),
            "daw" => ("The version that saved it, tempo, tracks, plugins, and the sound files it uses (marking missing ones)", "Filescape"),
            "dicom" => ("The scan (uncompressed, RLE, JPEG including 12-bit, JPEG-LS or JPEG 2000) in its window, and what kind of scan it is; patient details are never shown", "Filescape (craft-jpeg for 12-bit JPEG)"),
            "jpeg" => ("The picture, including 12-bit and arithmetic-coded JPEGs; channels one by one", "image (craft-jpeg for 12-bit and arithmetic-coded)"),
            "psd" => ("The flattened picture, with its layers, groups, text and smart objects listed", "Filescape (craft-psd for the layers)"),
            "fits" => ("The first picture, stretched so faint detail shows, with the object, telescope and exposure", "Filescape"),
            "model3d" => ("A shaded model to turn about; PLY point clouds are drawn as points and Gaussian splat scenes as splats, with their details", "Filescape (gltf for glTF, craft-mesh for FBX, COLLADA and Alembic)"),
            "icns" => ("The largest picture, with every size the icon holds (including @2x)", "Filescape"),
            "heif" => ("The picture", "The system (macOS; Windows with the HEIF and AV1 extensions; Linux with libheif or ffmpeg)"),
            _ => match self.category {
                Category::Picture => ("The picture; channels one by one", "image"),
                Category::LinearPicture => ("The picture with an exposure slider; every layer of a multilayer EXR", "image, exr"),
                Category::Drawing => ("The drawing, with its source a click away", "resvg"),
                Category::Font => ("A specimen: the alphabet and sample text", "Filescape (ttf-parser, ab_glyph)"),
                Category::Raw => ("The camera's own preview, and the camera, lens and exposure", "Filescape (kamadak-exif)"),
                Category::Photoshop => ("The flattened picture", "Filescape"),
                Category::SystemPicture => ("The picture", "The system"),
                Category::Video => ("A frame, playback and a filmstrip", "The system (AVFoundation, Media Foundation, or ffmpeg on Linux)"),
                Category::Audio => ("Cover, waveform, tags and playback", "The system, with lofty for tags"),
                Category::Pdf => ("Every page, in the pane and on map tiles", "hayro (the system for protected PDFs)"),
                Category::Colour => ("The colours drawn: a profile's gamut against sRGB and its tone curves, or a palette's swatches with names and values", "Filescape"),
                Category::Midi => ("A piano roll, with tempo and instruments", "midly"),
                Category::Database => ("Each table's columns, first rows, row count and size in the file, largest first; read-only", "SQLite (rusqlite)"),
                Category::Model => ("A shaded model to turn about", "Filescape (gltf for glTF)"),
                Category::Splat => ("The splats drawn on the graphics chip to turn, move and zoom about (points where it can't), with its splat count, colour detail, size and checks for stray or invisible splats", "Filescape"),
                Category::Cad => ("What the file says: the program that made it, units, author and parts (not drawn)", "Filescape"),
                Category::Saved => ("The picture the app saved inside the file, and the version that saved it", "Filescape"),
                Category::DiskImage => ("A disc's files and folders with sizes (ISO 9660 and UDF); a Mac disk image's files (DMG); a virtual disk's size, type and partitions; a Windows image's editions", "Filescape; DMG files through the system on a Mac, or 7-Zip"),
                Category::Science => ("The picture, with the scan's or telescope's details", "Filescape"),
                Category::ColourLut => ("A test picture before and after the colour change, slices through the cube, its format, size and precision, and Export as .cube", "Filescape"),
                Category::Music => ("SFZ: a key map of which samples play on which keys and velocities, marking missing samples. Scala: each degree against equal steps. AHAP: intensity and sharpness over time. Each with a table and its text", "Filescape"),
                Category::Program => ("What it's built for (processor, system and minimum version), the libraries it uses, its sections and signature; for WebAssembly, its imports and exports; for an .asar archive, its files. Nothing in it is run", "Filescape"),
                Category::AiModel => ("The model's details and metadata, the types its weights are stored as, and every tensor in a tree by name; for ONNX and Core ML, the inputs, outputs and operations used. The weights aren't loaded", "Filescape"),
                Category::Scene => ("A USDZ package's files, and its scene as a tree of prims when its first layer is text; a binary USD file's version", "Filescape"),
                Category::Texture => ("The largest picture (first mipmap level, face and layer), with its compression, size, mipmaps and faces", "Filescape (texture2ddecoder for compressed textures)"),
                Category::Numbers => ("A chart of the numbers (a line for a series, a heat map for a grid) with their range and mean, and a list of the file's arrays or variables. Python objects are never unpickled", "Filescape"),
                Category::Map => ("The shapes, tracks and places drawn (no map behind them), with distance, climb and times for tracks", "Filescape"),
                Category::Text | Category::Spreadsheet | Category::Document => ("A preview", "Filescape"),
            },
        }
    }
}

impl Format {
    /// Whether a file's first bytes (512 are enough) fit this format, for a file named as
    /// one. Names can't always be trusted: on a Mac `.exs` is often a Logic sampler instrument
    /// rather than an Elixir script, `.mts` a TypeScript module rather than a video, `.hdr` an
    /// XML file and `.tex` a RealityKit texture. A format says no only when the bytes clearly
    /// belong to something else; an empty or short head is accepted.
    pub fn accepts(&self, head: &[u8]) -> bool {
        if head.is_empty() {
            return true;
        }
        match self.id {
            // Radiance pictures always start with their signature.
            "hdr" => head.starts_with(b"#?"),
            // Colour profiles carry "acsp" at byte 36.
            "icc" => head.len() < 40 || head.get(36..40) == Some(b"acsp"),
            // .mat is also a 3D material or an Access shortcut, .nc also CNC G-code.
            "numbers" => crate::numbers::signed(head),
            "texture" | "icns" => crate::texture::signed(head),
            // .o, .so and .sys files are sometimes something else; programs have a signature.
            "program" => crate::program::signed(head),
            "wasm" => head.starts_with(b"\0asm"),
            "asar" => head.starts_with(&[4, 0, 0, 0]),
            "gguf" | "safetensors" | "onnx" | "coreml" => crate::modelfile::signed(self.exts[0], head),
            // Netpbm pictures can be plain text (P1, P2, P3).
            "pnm" => true,
            // Text and code: not if there are NUL bytes (UTF-16 with a byte-order mark is fine).
            "text" | "markdown" => is_text(head),
            // Binary formats named by extension: not if the file is plain text.
            "video" | "audio" | "midi" | "pdf" | "psd" | "font" | "raw" | "heif" | "exr" | "sqlite" | "dicom" | "diskimage" => !is_plain_text(head),
            _ => match self.category {
                Category::Picture => !is_plain_text(head),
                _ => true,
            },
        }
    }
}

/// No NUL bytes, or UTF-16 with a byte-order mark: may be text.
pub fn is_text(head: &[u8]) -> bool {
    head.starts_with(&[0xff, 0xfe]) || head.starts_with(&[0xfe, 0xff]) || !head.contains(&0)
}

/// Readable UTF-8 text through and through: no NULs or other control bytes than tabs and line
/// ends, and it decodes (a character cut off at the end is allowed).
pub fn is_plain_text(head: &[u8]) -> bool {
    if head.len() < 16 || head.iter().any(|&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c)) || head.contains(&0x7f) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && e.valid_up_to() + 4 > head.len(),
    }
}

/// Extensions of programs, libraries and compiled data that are never text, so tiles needn't
/// look inside them for a text snippet.
const NEVER_TEXT: &[&str] = &[
    "exe", "dll", "sys", "dylib", "so", "o", "a", "lib", "rlib", "rmeta", "bin", "node", "wasm", "pak", "car", "nib", "metallib", "class", "dex", "pyc", "dat", "idx",
];

/// Whether a file of this name is surely not text (see `NEVER_TEXT`).
pub fn never_text(name: &str) -> bool {
    NEVER_TEXT.contains(&crate::scan::ext_of(name).to_ascii_lowercase().as_str())
}

/// The format of a file from its name and first bytes: the name's format when the bytes fit it,
/// otherwise the format the bytes' signature says. None when neither knows.
pub fn detect(name: &str, head: &[u8]) -> Option<&'static Format> {
    match by_name(name) {
        Some(f) if f.accepts(head) => Some(f),
        _ => sniff(head),
    }
}

/// The Supported formats page's table (see `docs/src/reference/formats.md`).
pub fn markdown() -> String {
    let mut out = String::from("| Format | Extensions | What the preview shows | Read by |\n|---|---|---|---|\n");
    let exts = |e: &[&str]| e.iter().map(|x| format!("`.{x}`")).collect::<Vec<_>>().join(" ");
    for f in FORMATS {
        let (see, by) = f.about();
        out.push_str(&format!("| {} | {} | {see} | {by} |\n", f.name, exts(f.exts)));
    }
    out.push_str(&format!(
        "| Archives | {} | A tree of what's inside, with sizes and how much was saved | Filescape (zip, sevenz-rust2, tar); RAR through 7-Zip, bsdtar or unar on the computer |\n",
        exts(&["zip", "7z", "rar", "tar", "tar.gz", "tgz", "tar.xz", "txz", "tar.bz2", "tbz2", "tar.zst", "tzst"])
    ));
    out.push_str(&format!(
        "| Comic book (zip) | {} | Its pages, on map tiles: the first page, and arrows to turn the rest | Filescape (zip, image) |\n",
        exts(&["cbz"])
    ));
    out.push_str(&format!(
        "| Compressed files | {} | Not shown inside; **Extract** unpacks the file beside the original | Filescape (flate2, lzma-rust2, bzip2, ruzstd) |\n",
        exts(&["gz", "xz", "bz2", "zst"])
    ));
    out
}

/// Files with no extension that are text by name.
const TEXT_NAMES: &[&str] = &["readme", "license", "makefile", "dockerfile", "changelog", "authors"];

pub static FORMATS: &[Format] = &[
    Format { id: "png", name: "PNG image", category: Category::Picture, exts: &["png"] },
    Format { id: "jpeg", name: "JPEG image", category: Category::Picture, exts: &["jpg", "jpeg", "jpe"] },
    Format { id: "gif", name: "GIF image", category: Category::Picture, exts: &["gif"] },
    Format { id: "webp", name: "WebP image", category: Category::Picture, exts: &["webp"] },
    Format { id: "jxl", name: "JPEG XL image", category: Category::Picture, exts: &["jxl"] },
    Format { id: "jp2", name: "JPEG 2000 image", category: Category::Picture, exts: &["jp2", "j2k", "j2c", "jpc", "jpf", "jpg2"] },
    Format { id: "tiff", name: "TIFF image", category: Category::Picture, exts: &["tif", "tiff"] },
    Format { id: "bmp", name: "BMP image", category: Category::Picture, exts: &["bmp"] },
    Format { id: "tga", name: "Targa image", category: Category::Picture, exts: &["tga"] },
    Format { id: "ico", name: "Windows icon", category: Category::Picture, exts: &["ico"] },
    Format { id: "qoi", name: "QOI image", category: Category::Picture, exts: &["qoi"] },
    Format { id: "pnm", name: "Netpbm image", category: Category::Picture, exts: &["pbm", "pgm", "ppm", "pnm"] },
    Format {
        id: "raw",
        name: "Camera RAW photo",
        category: Category::Raw,
        exts: &[
            "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "dng", "raf", "orf", "rw2", "rwl", "pef", "srw", "erf", "3fr", "fff", "iiq", "mos", "mef", "mrw",
            "x3f", "kdc", "dcr",
        ],
    },
    Format { id: "psd", name: "Photoshop document", category: Category::Photoshop, exts: &["psd", "psb"] },
    Format { id: "heif", name: "HEIC or AVIF picture", category: Category::SystemPicture, exts: &["heic", "heif", "hif", "avif"] },
    Format { id: "exr", name: "OpenEXR image", category: Category::LinearPicture, exts: &["exr"] },
    Format { id: "hdr", name: "Radiance HDR image", category: Category::LinearPicture, exts: &["hdr"] },
    Format { id: "svg", name: "SVG drawing", category: Category::Drawing, exts: &["svg", "svgz"] },
    Format { id: "font", name: "Font", category: Category::Font, exts: &["ttf", "otf", "ttc", "otc", "woff", "woff2"] },
    Format { id: "markdown", name: "Markdown", category: Category::Text, exts: &["md", "markdown"] },
    Format {
        id: "text",
        name: "Text, code and settings",
        category: Category::Text,
        exts: &[
            "txt", "rst", "log", "json", "jsonl", "xml", "yaml", "yml", "toml", "ini", "cfg", "conf", "rs", "py", "js", "mjs", "ts",
            "tsx", "jsx", "c", "h", "cpp", "hpp", "cc", "cs", "java", "kt", "go", "rb", "php", "swift", "m", "mm", "sh", "bash", "zsh", "fish", "ps1",
            "psm1", "bat", "cmd", "lua", "sql", "html", "htm", "css", "scss", "less", "vue", "svelte", "vex", "mel",
            "nk", "usda", "mtlx", "rematerial", "rematerialdefinition", "mtl", "gitignore", "dockerfile", "makefile", "cmake", "gradle", "properties", "env", "srt", "vtt", "tex", "bib",
            "r", "jl", "dart", "zig", "nim", "ex", "exs", "erl", "hs", "ml", "clj", "scala", "pl", "pm", "tcl", "diff", "patch", "lock",
        ],
    },
    // Shader source: shown as text, with what Filescape reads from it (crate::shader).
    Format { id: "shader", name: "Shader source (GLSL, WGSL, HLSL, Metal, OSL, MDL and more)", category: Category::Text, exts: crate::shader::TEXT_EXTS },
    // Compiled shaders: described from their headers, never run.
    Format { id: "shaderbin", name: "Compiled shader (SPIR-V, Metal library, DirectX bytecode)", category: Category::Document, exts: crate::shader::COMPILED_EXTS },
    Format {
        id: "video",
        name: "Video",
        category: Category::Video,
        exts: &["mp4", "m4v", "mov", "mkv", "avi", "wmv", "webm", "mpg", "mpeg", "m2ts", "mts", "3gp", "flv", "mxf"],
    },
    Format {
        id: "audio",
        name: "Sound",
        category: Category::Audio,
        exts: &["mp3", "wav", "flac", "m4a", "aac", "ogg", "oga", "opus", "wma", "aif", "aiff", "alac", "caf", "m4r", "aifc", "au", "snd"],
    },
    Format { id: "csv", name: "CSV or TSV table", category: Category::Spreadsheet, exts: &["csv", "tsv", "tab"] },
    Format { id: "sqlite", name: "SQLite database", category: Category::Database, exts: &["sqlite", "sqlite3", "db", "db3", "s3db", "sl3"] },
    Format { id: "model3d", name: "3D model", category: Category::Model, exts: &["stl", "obj", "ply", "gltf", "glb", "3mf", "fbx", "dae", "abc"] },
    Format { id: "spz", name: "Gaussian splat scene (SPZ)", category: Category::Splat, exts: &["spz"] },
    Format { id: "splat", name: "Gaussian splat scene (SPLAT, KSPLAT, SOG, LCC, LCC2)", category: Category::Splat, exts: &["splat", "ksplat", "sog", "lcc", "lcc2"] },
    Format { id: "dxf", name: "DXF drawing", category: Category::Cad, exts: &["dxf"] },
    Format { id: "cad", name: "CAD model (DWG, STEP, IGES)", category: Category::Cad, exts: &["dwg", "step", "stp", "p21", "iges", "igs"] },
    Format { id: "iwork", name: "Pages, Numbers and Keynote", category: Category::Saved, exts: &["pages", "numbers", "key"] },
    Format {
        id: "creative",
        name: "Design and 3D app files (Sketch, Affinity, CorelDRAW, SketchUp, Blender, Cinema 4D, 3ds Max, Maya, Houdini)",
        category: Category::Saved,
        exts: &["sketch", "afdesign", "afphoto", "afpub", "aftemplate", "cdr", "skp", "blend", "c4d", "max", "ma", "mb", "hip", "hipnc", "hiplc"],
    },
    Format {
        id: "craft",
        name: "Craft Apps files (PhotoCraft, VectorCraft, EffectCraft, FigCraft, DesignCraft, TextureCraft, DeckCraft, AniCraft, MaterialCraft, FilmCraft, SoundCraft)",
        category: Category::Saved,
        exts: &["pcraft", "vectorcraft", "drawcraft", "vctemplate", "ecproj", "ectemplate", "figcraft", "designcraft", "tcraft", "deckcraft", "anicraft", "mcraft", "fcproj", "scraft", "scraftz"],
    },
    Format { id: "aep", name: "After Effects project", category: Category::Saved, exts: &["aep", "aepx"] },
    Format { id: "paint", name: "Painting app files (Krita, OpenRaster, Figma export)", category: Category::Saved, exts: &["kra", "krz", "ora", "fig"] },
    Format { id: "layered", name: "GIMP and Paint.NET pictures", category: Category::Saved, exts: &["xcf", "xcf.gz", "pdn"] },
    Format { id: "daw", name: "Music project (Ableton Live, REAPER, FL Studio, Cubase, Nuendo, Logic Pro)", category: Category::Document, exts: &["als", "rpp", "flp", "cpr", "npr", "logicx"] },
    Format { id: "swiftmodule", name: "Swift module", category: Category::Document, exts: &["swiftmodule", "swiftinterface"] },
    Format { id: "dicom", name: "DICOM medical image", category: Category::Science, exts: &["dcm", "dicom"] },
    Format { id: "diskimage", name: "Disk image", category: Category::DiskImage, exts: &["iso", "img", "dmg", "vhd", "vhdx", "avhdx", "vmdk", "qcow2", "qcow", "vdi", "wim", "esd"] },
    Format { id: "scube", name: "Apple Core Image colour cube (LUT)", category: Category::ColourLut, exts: &["scube"] },
    Format { id: "lut", name: "Colour LUT (.cube, .3dl, .3dlut, .zcube, .spi1d, .spi3d, .csp)", category: Category::ColourLut, exts: &["cube", "3dl", "3dlut", "zcube", "spi1d", "spi3d", "csp"] },
    Format { id: "fits", name: "FITS astronomy image", category: Category::Science, exts: &["fits", "fit", "fts"] },
    Format { id: "map", name: "Map data (GeoJSON, GPX, KML)", category: Category::Map, exts: &["geojson", "gpx", "kml", "kmz"] },
    Format { id: "sfz", name: "SFZ sampler instrument", category: Category::Music, exts: &["sfz"] },
    Format { id: "scala", name: "Scala tuning", category: Category::Music, exts: &["scl"] },
    Format { id: "ahap", name: "Apple haptic pattern", category: Category::Music, exts: &["ahap"] },
    Format { id: "texture", name: "GPU texture (DDS, KTX, KTX2, ASTC, PVR)", category: Category::Texture, exts: &["dds", "ktx", "ktx2", "astc", "pvr"] },
    Format { id: "icns", name: "Apple icon", category: Category::Texture, exts: &["icns"] },
    Format { id: "numbers", name: "Arrays of numbers (NumPy .npy/.npz, MATLAB .mat, netCDF .nc, Weka .arff)", category: Category::Numbers, exts: &["npy", "npz", "mat", "nc", "cdf", "nc3", "nc4", "netcdf", "arff"] },
    Format { id: "program", name: "Program or library (Mac, Linux, Windows DLL)", category: Category::Program, exts: &["dylib", "so", "dll", "sys", "ocx", "cpl", "drv", "efi", "ko", "node", "elf", "axf", "o"] },
    Format { id: "wasm", name: "WebAssembly module", category: Category::Program, exts: &["wasm"] },
    Format { id: "asar", name: "Electron app archive", category: Category::Program, exts: &["asar"] },
    Format { id: "usd", name: "USD scene (package or binary)", category: Category::Scene, exts: &["usdz", "usdc", "usd"] },
    Format { id: "gguf", name: "GGUF model", category: Category::AiModel, exts: &["gguf"] },
    Format { id: "safetensors", name: "safetensors weights", category: Category::AiModel, exts: &["safetensors"] },
    Format { id: "onnx", name: "ONNX model", category: Category::AiModel, exts: &["onnx"] },
    Format { id: "coreml", name: "Core ML model", category: Category::AiModel, exts: &["mlmodel"] },
    Format { id: "icc", name: "ICC colour profile", category: Category::Colour, exts: &["icc", "icm"] },
    Format { id: "palette", name: "Colour palette (Mac colour list, Adobe ASE, Photoshop ACO/ACT, GIMP, Xcode theme)", category: Category::Colour, exts: &["clr", "ase", "aco", "act", "gpl", "xccolortheme"] },
    Format { id: "midi", name: "MIDI music", category: Category::Midi, exts: &["mid", "midi", "kar"] },
    Format { id: "pdf", name: "PDF document", category: Category::Pdf, exts: &["pdf"] },
    Format { id: "docx", name: "Word document", category: Category::Document, exts: &["docx", "docm", "dotx"] },
    Format { id: "sheet", name: "Spreadsheet", category: Category::Spreadsheet, exts: &["xlsx", "xlsm", "xlsb", "xls", "xltx", "xltm", "ods", "ots"] },
    Format { id: "odt", name: "OpenDocument text", category: Category::Document, exts: &["odt", "ott"] },
    Format { id: "pptx", name: "PowerPoint presentation", category: Category::Document, exts: &["pptx", "pptm", "ppsx", "potx"] },
    Format { id: "odp", name: "OpenDocument presentation", category: Category::Document, exts: &["odp", "otp"] },
    Format { id: "epub", name: "EPUB book", category: Category::Document, exts: &["epub"] },
    Format { id: "mail", name: "Email message", category: Category::Document, exts: &["eml", "emlx"] },
    Format { id: "mbox", name: "Mailbox", category: Category::Document, exts: &["mbox", "mbx"] },
    Format { id: "vcard", name: "Contact cards (vCard)", category: Category::Document, exts: &["vcf", "vcard"] },
    Format { id: "ical", name: "Calendar (iCalendar)", category: Category::Document, exts: &["ics", "ical", "ifb"] },
];

fn by_ext() -> &'static HashMap<&'static str, &'static Format> {
    static MAP: OnceLock<HashMap<&'static str, &'static Format>> = OnceLock::new();
    MAP.get_or_init(|| FORMATS.iter().flat_map(|f| f.exts.iter().map(move |e| (*e, f))).collect())
}

/// The format of a file, from its name alone.
pub fn by_name(name: &str) -> Option<&'static Format> {
    let ext = crate::scan::ext_of(name).to_ascii_lowercase();
    if ext == "gz" && name.to_ascii_lowercase().ends_with(".xcf.gz") {
        return Some(Format::get("layered"));
    }
    if ext.is_empty() {
        let lower = name.to_ascii_lowercase();
        return TEXT_NAMES.contains(&lower.as_str()).then(|| Format::get("text"));
    }
    by_ext().get(ext.as_str()).copied()
}

/// The format these first bytes of a file belong to, for the formats with a signature. 32
/// bytes are enough.
pub fn sniff(head: &[u8]) -> Option<&'static Format> {
    let at = |i: usize, sig: &[u8]| head.get(i..i + sig.len()) == Some(sig);
    let id = if at(0, b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if at(0, b"\xff\xd8\xff") {
        "jpeg"
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        "gif"
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        "webp"
    } else if at(0, b"\xff\x0a") || at(0, b"\0\0\0\x0cJXL \r\n\x87\n") {
        "jxl"
    } else if at(0, b"\0\0\0\x0cjP  \r\n\x87\n") || at(0, b"\xff\x4f\xff\x51") {
        "jp2"
    } else if at(0, b"II*\0") || at(0, b"MM\0*") {
        "tiff"
    } else if at(0, b"qoif") {
        "qoi"
    } else if at(0, b"\x76\x2f\x31\x01") {
        "exr"
    } else if at(0, b"#?RADIANCE") || at(0, b"#?RGBE") {
        "hdr"
    } else if at(0, b"\0\x01\0\0") || at(0, b"OTTO") || at(0, b"ttcf") || at(0, b"true") || at(0, b"wOFF") || at(0, b"wOF2") {
        "font"
    } else if at(0, b"caff") || at(0, b".snd") || (at(0, b"FORM") && at(8, b"AIFC")) {
        "audio"
    } else if at(0, b"DDS ") || at(0, b"\xabKTX 11\xbb\r\n\x1a\n") || at(0, b"\xabKTX 20\xbb\r\n\x1a\n") || at(0, &[0x13, 0xab, 0xa1, 0x5c]) || at(0, b"PVR\x03") {
        "texture"
    } else if at(0, b"\x7fELF") || (at(0, b"MZ") && !is_plain_text(head)) || crate::program::mac(head) {
        "program"
    } else if at(0, b"\0asm") {
        "wasm"
    } else if at(0, b"GGUF") {
        "gguf"
    } else if at(0, b"icns") {
        "icns"
    } else if at(0, b"\x93NUMPY") || at(0, b"MATLAB 5.0 MAT-file") || at(0, b"CDF\x01") || at(0, b"CDF\x02") {
        "numbers"
    } else if at(36, b"acsp") {
        "icc"
    } else if at(0, b"ASEF") {
        "palette"
    } else if at(0, b"8BPS") {
        "psd"
    } else if at(0, crate::tables::SQLITE_MAGIC) {
        "sqlite"
    } else if at(0, b"NGSP") {
        "spz"
    } else if at(0, b"glTF") {
        "model3d"
    } else if at(0, b"MThd") {
        "midi"
    } else if at(0, b"BEGIN:VCARD") {
        "vcard"
    } else if at(0, b"BEGIN:VCALENDAR") {
        "ical"
    } else if at(0, b"Return-Path: ") || at(0, b"Received: ") || at(0, b"MIME-Version: ") {
        "mail"
    } else if at(0, b"FLhd") {
        "daw"
    } else if at(0, b"<REAPER_PROJECT") {
        "daw"
    } else if at(128, b"DICM") {
        "dicom"
    } else if at(0, b"SIMPLE  =") {
        "fits"
    } else if at(0, b"vhdxfile") || at(0, b"QFI\xfb") || at(0, b"KDMV") || at(0, b"MSWIM\0\0\0") || at(0, b"conectix") {
        "diskimage"
    } else if at(0, b"BLENDER") {
        "creative"
    } else if at(0, b"ISO-10303-21;") {
        "cad"
    } else if at(0, b"%PDF-") {
        "pdf"
    } else if at(4, b"ftyp") {
        // ISO media: video, unless the brand says it's a picture (HEIC, AVIF) or sound.
        match head.get(8..12) {
            Some(b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"mif1" | b"msf1" | b"avif" | b"avis") => "heif",
            Some(b"M4A " | b"M4B ") => "audio",
            _ => "video",
        }
    } else if at(0, b"\x1a\x45\xdf\xa3") {
        "video" // Matroska and WebM
    } else if at(0, b"RIFF") && at(8, b"AVI ") {
        "video"
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        "audio"
    } else if at(0, b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        "audio"
    } else if at(0, b"fLaC") || at(0, b"OggS") || at(0, b"ID3") {
        "audio"
    } else {
        return None;
    };
    Some(Format::get(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_extension_belongs_to_one_format() {
        let mut seen = std::collections::HashSet::new();
        for f in FORMATS {
            for e in f.exts {
                assert_eq!(*e, e.to_ascii_lowercase(), "{e} isn't lower case");
                assert!(seen.insert(*e), "{e} is listed twice");
            }
        }
        for id in ["png", "jpeg", "gif", "webp", "tiff", "qoi", "exr", "hdr", "pdf", "video", "audio", "text", "svg", "docx", "odt"] {
            Format::get(id);
        }
    }

    #[test]
    fn names_and_signatures() {
        assert_eq!(by_name("Photo.JPG").map(|f| f.id), Some("jpeg"));
        assert_eq!(by_name("README").map(|f| f.id), Some("text"));
        assert_eq!(by_name("notes.md").map(|f| f.category), Some(Category::Text));
        assert!(by_name("thing.unknownext").is_none());
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").map(|f| f.id), Some("png"));
        assert_eq!(sniff(b"%PDF-1.7\n").map(|f| f.id), Some("pdf"));
        assert_eq!(sniff(b"\0\0\0\x18ftypqt  \0\0\0\0").map(|f| f.id), Some("video"));
        assert_eq!(sniff(b"\0\0\0\x18ftypM4A \0\0\0\0").map(|f| f.id), Some("audio"));
        assert_eq!(sniff(b"\0\0\0\x18ftypheic\0\0\0\0").map(|f| f.id), Some("heif"));
        assert!(sniff(b"hello, world").is_none());
        assert_eq!(sniff(b"OTTO\0\x0b\0\x80").map(|f| f.id), Some("font"));
        assert_eq!(by_name("Inter.TTF").map(|f| f.category), Some(Category::Font));
        assert_eq!(by_name("tune.MID").map(|f| f.category), Some(Category::Midi));
        assert_eq!(sniff(b"MThd\0\0\0\x06").map(|f| f.id), Some("midi"));
        assert_eq!(sniff(b"BEGIN:VCALENDAR\r\n").map(|f| f.id), Some("ical"));
        assert_eq!(by_name("Inbox.mbox").map(|f| f.id), Some("mbox"));
    }

    #[test]
    fn content_beats_a_misleading_name() {
        // A Logic sampler instrument named .exs (Elixir by name): binary, so not text.
        assert_eq!(detect("Flute iOS KB.exs", b"\x01\x01\x00\x40\x50\0\0\0TBOS(null)\0").map(|f| f.id), None);
        assert_eq!(detect("mix.exs", b"defmodule Mix do\n  use Mix.Project\nend\n").map(|f| f.id), Some("text"));
        // A TypeScript module named .mts: text, so not a video.
        assert_eq!(detect("index.d.mts", b"export declare function f(): void;\n").map(|f| f.id), None);
        assert_eq!(detect("clip.mts", b"\x47\x40\x00\x10\x00\x00\xb0\x0d\x00\x01\xc1\x00\x00\x00\x01\xf0\x00").map(|f| f.id), Some("video"));
        // An XML file named .hdr isn't a Radiance picture; a real one is.
        assert_eq!(detect("pipeline.hdr", b"<?xml version=\"1.0\"?>\n<NUANCE>").map(|f| f.id), None);
        assert_eq!(detect("sky.hdr", b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n").map(|f| f.id), Some("hdr"));
        // A RealityKit texture named .tex is a TIFF, not LaTeX.
        assert_eq!(detect("RKObjectMode3.tex", b"MM\0*\0\0\0\x08\0\x10\x01\0").map(|f| f.id), Some("tiff"));
        assert_eq!(detect("paper.tex", b"\\documentclass{article}\n").map(|f| f.id), Some("text"));
        // An Akai MPC drum sequence (.sxq) is MIDI inside.
        assert_eq!(detect("Kit 118.sxq", b"MThd\0\0\0\x06\0\x01").map(|f| f.id), Some("midi"));
        // UTF-16 text with a byte-order mark stays text; short or empty heads are trusted.
        assert!(Format::get("text").accepts(b"\xff\xfeh\0i\0"));
        assert!(Format::get("video").accepts(b""));
        assert!(Format::get("png").accepts(b"short"));
        assert!(Format::get("pnm").accepts(b"P3\n2 2\n255\n255 0 0  0 255 0\n0 0 255  255 255 255\n"));
    }
}
