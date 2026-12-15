use anyhow::{Context, Result, bail};
use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use vkarma_model3d::{Model3dLoadOptions, Model3dScene, raster};

struct CliArgs {
    input: PathBuf,
    output: PathBuf,
    size: u32,
    max_ram_mb: u64,
    max_file_mb: u64,
}

fn parse_input_path(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("file://") {
        let stripped = if let Some(after_host) = rest.strip_prefix("localhost") {
            after_host
        } else if rest.starts_with('/') {
            rest
        } else {
            rest.find('/').map(|idx| &rest[idx..]).unwrap_or(rest)
        };
        let decoded = percent_encoding::percent_decode_str(stripped).decode_utf8_lossy();
        PathBuf::from(decoded.as_ref())
    } else {
        PathBuf::from(raw)
    }
}

fn parse_args() -> Result<CliArgs> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "Usage: vkarma-thumb3d --input <path|file://uri> --output <png-path> [--size 256] [--max-ram-mb 640] [--max-file-mb 150]"
        );
        std::process::exit(0);
    }

    let mut input: Option<String> = None;
    let mut output: Option<String> = None;
    let mut size: u32 = 256;
    let mut max_ram_mb: u64 = 640;
    let mut max_file_mb: u64 = 150;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--input" | "-i" => {
                i += 1;
                input = args.get(i).cloned();
            }
            "--output" | "-o" => {
                i += 1;
                output = args.get(i).cloned();
            }
            "--size" | "-s" => {
                i += 1;
                if let Some(val) = args.get(i) {
                    size = val.parse().context("invalid --size value")?;
                }
            }
            "--max-ram-mb" => {
                i += 1;
                if let Some(val) = args.get(i) {
                    max_ram_mb = val.parse().context("invalid --max-ram-mb value")?;
                }
            }
            "--max-file-mb" => {
                i += 1;
                if let Some(val) = args.get(i) {
                    max_file_mb = val.parse().context("invalid --max-file-mb value")?;
                }
            }
            other if !other.starts_with('-') => {
                positional.push(other.to_string());
            }
            other => bail!("unknown flag: {other}"),
        }
        i += 1;
    }

    if input.is_none() && !positional.is_empty() {
        input = Some(positional.remove(0));
    }
    if output.is_none() && !positional.is_empty() {
        output = Some(positional.remove(0));
    }
    if !positional.is_empty() {
        size = positional[0].parse().context("invalid positional size")?;
    }

    let input_raw = input.context("missing --input path")?;
    let output_raw = output.context("missing --output path")?;
    Ok(CliArgs {
        input: parse_input_path(&input_raw),
        output: PathBuf::from(output_raw),
        size: size.clamp(32, 1024),
        max_ram_mb,
        max_file_mb,
    })
}

fn apply_address_space_limit(max_ram_mb: u64) {
    if max_ram_mb == 0 {
        return;
    }
    let bytes = max_ram_mb.saturating_mul(1024 * 1024);
    let rlim = libc::rlimit {
        rlim_cur: bytes,
        rlim_max: bytes,
    };
    // Best-effort hard virtual memory cap so pathological files fail cleanly instead of triggering OOM.
    unsafe {
        let _ = libc::setrlimit(libc::RLIMIT_AS, &rlim);
    }
}

fn acquire_single_slot_lock() -> Option<std::fs::File> {
    let lock_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let lock_path = lock_dir.join("vkarma-thumb3d.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(lock_path)
        .ok()?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc == 0 { Some(file) } else { None }
}

fn run() -> Result<()> {
    let cli = parse_args()?;
    apply_address_space_limit(cli.max_ram_mb);
    let _lock = acquire_single_slot_lock();

    let mut opts = Model3dLoadOptions::thumbnail();
    if cli.max_file_mb > 0 {
        opts.max_file_bytes = cli.max_file_mb.saturating_mul(1024 * 1024);
    } else {
        opts.max_file_bytes = u64::MAX;
    }

    let scene = Model3dScene::load_with_options(&cli.input, &opts)?;
    let thumb = raster::render_thumbnail(&scene, cli.size);
    drop(scene);

    if let Some(parent) = cli.output.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    thumb
        .save_with_format(&cli.output, image::ImageFormat::Png)
        .with_context(|| format!("Failed to save thumbnail PNG to {}", cli.output.display()))?;
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("vkarma-thumb3d: {err:#}");
        std::process::exit(1);
    }
}
