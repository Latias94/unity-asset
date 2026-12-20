use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::{Path, PathBuf};
use unity_asset::ObjectLocator;

#[derive(Parser)]
#[command(version, about = "Inspect, export and edit Unity assets")]
pub struct Cli {
    /// Workers for recursive commands. Zero uses available parallelism.
    #[arg(long, global = true, default_value_t = 0)]
    pub jobs: usize,
    /// External JSON registry, TPK file or AssetRipper InfoJson directory.
    #[arg(long, global = true)]
    pub typetree_registry: Vec<PathBuf>,
    #[arg(long, global = true, value_name = "KEY")]
    pub unitycn_key: Option<String>,
    #[arg(long, global = true, value_name = "DIR")]
    pub managed_dir: Option<PathBuf>,
    #[arg(long, global = true, value_name = "FILE")]
    pub il2cpp_metadata: Option<PathBuf>,
    #[arg(long, global = true, value_name = "FILE", requires = "il2cpp_metadata")]
    pub il2cpp_binary: Option<PathBuf>,
    #[arg(long, global = true)]
    pub no_builtin_tpk: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct Input {
    #[arg(value_name = "INPUT")]
    path: Option<PathBuf>,
    #[arg(short, long)]
    input: Option<PathBuf>,
}
impl Input {
    pub fn path(&self) -> &Path {
        self.path
            .as_deref()
            .or(self.input.as_deref())
            .expect("required input group")
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Parse a Unity YAML document or recursively scan a directory.
    ParseYaml {
        #[command(flatten)]
        input: Input,
        #[arg(short, long, value_enum, default_value = "summary")]
        format: YamlFormat,
    },
    /// List every directory node, including streamed resources.
    ListBundle {
        #[command(flatten)]
        input: Input,
        #[arg(long)]
        json: bool,
    },
    /// List objects and reusable locator keys without decoding whole objects.
    ListObjects(List),
    /// Resolve container paths and their preload tables.
    FindObject {
        #[command(flatten)]
        input: Input,
        #[arg(long, default_value = "*")]
        pattern: String,
        #[arg(long)]
        json: bool,
    },
    /// Read a single object by locator key or signed path ID.
    InspectObject(Inspect),
    /// Scan binary pointers and report resolved targets.
    #[command(name = "scan-pptr")]
    ScanPptr(Graph),
    /// Show outgoing dependencies, optionally rooted at one path ID.
    Deps(Graph),
    /// Build a reference graph including editor YAML.
    #[command(visible_alias = "graph")]
    ProjectGraph(Graph),
    /// Summarize container headers and serialized file versions.
    Stats(Stats),
    /// Count signed object IDs in each serialized file.
    #[command(name = "stats-pathid")]
    StatsPathid(Stats),
    /// Write embedded and generated type trees as a schema 2 JSON registry.
    #[command(name = "dump-typetree-registry")]
    DumpRegistry {
        /// Unity version for generated trees (defaults to INPUT's version or 2021.3.0f1).
        #[arg(long, value_name = "VER")]
        unity_version: Option<String>,
        #[arg(value_name = "INPUT", conflicts_with = "input")]
        path: Option<PathBuf>,
        #[arg(short, long)]
        input: Option<PathBuf>,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Export raw objects or decode supported media.
    Export(Export),
    /// Rewrite a bundle or directory of bundles using the selected compression.
    Repack(Repack),
    /// Patch an existing YAML field by anchor and dot/index path.
    EditYaml(YamlEdit),
    /// Replace TextAsset.m_Script in a serialized file or bundle.
    EditTextAsset(TextEdit),
    #[cfg(feature = "decode")]
    EditTexture(TextureEdit),
    /// Install or print the embedded AI agent SKILL.md for unity-asset.
    Skill(SkillArgs),
}
#[derive(Clone, Copy, ValueEnum)]
pub enum YamlFormat {
    Summary,
    Detailed,
    Json,
}
#[derive(Clone, Copy, ValueEnum)]
pub enum GraphFormat {
    Summary,
    Json,
    Dot,
}
#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    #[value(alias = "all")]
    Auto,
    Bundle,
    #[value(alias = "serialized-file")]
    Serialized,
    #[value(alias = "webfile")]
    Web,
}
#[derive(Clone, Copy, ValueEnum)]
pub enum Packer {
    None,
    Lz4,
    Lz4hc,
    Lzma,
    Original,
}

#[derive(Args)]
pub struct List {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, value_enum, default_value = "auto")]
    pub kind: Kind,
    #[arg(long, value_delimiter = ',')]
    pub class_id: Vec<i32>,
    #[arg(long)]
    pub json: bool,
}
#[derive(Args)]
pub struct Inspect {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, required_unless_present = "path_id", conflicts_with = "path_id")]
    pub key: Option<ObjectLocator>,
    #[arg(long, allow_negative_numbers = true)]
    pub path_id: Option<i64>,
    /// Require complete schema coverage and exact object consumption.
    #[arg(long)]
    pub strict: bool,
    #[arg(long)]
    pub json: bool,
}
#[derive(Args)]
pub struct Graph {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, value_enum, default_value = "summary")]
    pub format: GraphFormat,
    #[arg(long, allow_negative_numbers = true)]
    pub path_id: Option<i64>,
    /// Report reference resolution counts and unresolved references for the input.
    #[arg(long)]
    pub diagnostics: bool,
    /// Limit traversal to this distance from --path-id (the root is at depth zero).
    #[arg(long, requires = "path_id")]
    pub max_depth: Option<usize>,
    /// Limit traversal to this many nodes, including the root.
    #[arg(long, requires = "path_id")]
    pub max_nodes: Option<usize>,
    #[arg(short, long)]
    pub output: Option<PathBuf>,
}
#[derive(Args)]
pub struct Stats {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, value_enum, default_value = "auto")]
    pub kind: Kind,
    #[arg(long)]
    pub check_duplicates: bool,
    #[arg(long)]
    pub json: bool,
}
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq, serde::Serialize)]
pub enum AudioFormat {
    Wav,
    Ogg,
}
#[cfg(feature = "decode")]
#[derive(Args)]
pub struct TextureEdit {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, allow_negative_numbers = true)]
    pub path_id: i64,
    #[arg(long)]
    pub image: PathBuf,
    #[arg(long, value_name = "FMT")]
    pub format: Option<String>,
    #[arg(short, long)]
    pub output: PathBuf,
    #[arg(long, value_enum, default_value = "original")]
    pub packer: Packer,
    #[arg(long)]
    pub verify: bool,
}
#[derive(Args)]
pub struct Export {
    #[arg(long, value_enum, default_value = "wav")]
    pub audio_format: AudioFormat,
    #[arg(long, requires = "decode")]
    pub cascade: bool,
    #[command(flatten)]
    pub input: Input,
    #[arg(short, long)]
    pub output: PathBuf,
    #[arg(long, value_enum, default_value = "auto")]
    pub kind: Kind,
    #[arg(long, value_delimiter = ',')]
    pub class_id: Vec<i32>,
    #[arg(long)]
    pub decode: bool,
    /// JSON Lines report, defaulting to manifest.jsonl in the output directory.
    #[arg(long)]
    pub manifest: Option<PathBuf>,
    /// Reuse matching successful outputs from a previous JSON Lines report.
    #[arg(long, conflicts_with = "retry_failed_from")]
    pub resume: Option<PathBuf>,
    /// Select only previously failed objects or sources.
    #[arg(long)]
    pub retry_failed_from: Option<PathBuf>,
    #[arg(long)]
    pub continue_on_error: bool,
    #[arg(long)]
    pub overwrite: bool,
    #[arg(long)]
    pub dry_run: bool,
}
#[derive(Args)]
pub struct Repack {
    #[command(flatten)]
    pub input: Input,
    #[arg(short, long, required_unless_present = "dry_run")]
    pub output: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "original")]
    pub packer: Packer,
    #[arg(long)]
    pub verify: bool,
    #[arg(long)]
    pub dry_run: bool,
}
#[derive(Args)]
pub struct YamlEdit {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, allow_negative_numbers = true)]
    pub anchor: i64,
    #[arg(long)]
    pub field: String,
    #[arg(long, allow_negative_numbers = true)]
    pub value: String,
    #[arg(
        short,
        long,
        required_unless_present_any = ["in_place", "dry_run"],
        conflicts_with = "in_place"
    )]
    pub output: Option<PathBuf>,
    #[arg(long)]
    pub in_place: bool,
    #[arg(long)]
    pub dry_run: bool,
}
#[derive(Args)]
pub struct TextEdit {
    #[command(flatten)]
    pub input: Input,
    #[arg(long, allow_negative_numbers = true)]
    pub path_id: i64,
    #[arg(
        long,
        required_unless_present = "from_file",
        conflicts_with = "from_file"
    )]
    pub text: Option<String>,
    #[arg(long)]
    pub from_file: Option<PathBuf>,
    #[arg(short, long)]
    pub output: PathBuf,
    #[arg(long, value_enum, default_value = "original")]
    pub packer: Packer,
    #[arg(long)]
    pub verify: bool,
}
#[derive(Clone, Copy, ValueEnum)]
pub enum SkillTarget {
    /// Universal Agent Skills directory (~/.agents/skills or ./.agents/skills).
    Agents,
    /// Claude Code skills directory (~/.claude/skills or ./.claude/skills).
    Claude,
    /// Codex skills directory (~/.codex/skills or ./.codex/skills).
    Codex,
}
impl SkillTarget {
    pub fn rel_dir(self) -> &'static str {
        match self {
            Self::Agents => ".agents/skills",
            Self::Claude => ".claude/skills",
            Self::Codex => ".codex/skills",
        }
    }
}
#[derive(Args)]
pub struct SkillArgs {
    #[command(subcommand)]
    pub command: SkillCommand,
}
#[derive(Subcommand)]
pub enum SkillCommand {
    /// Install the embedded SKILL.md into an AI agent skills directory.
    Install {
        /// Target agent skills layout.
        #[arg(long, value_enum, default_value_t = SkillTarget::Agents)]
        target: SkillTarget,
        /// Install into the current directory instead of the user's home directory.
        #[arg(long)]
        project: bool,
        /// Override the parent skills directory directly.
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
    },
    /// Print the embedded SKILL.md to stdout.
    Print,
}
