mod config;
mod formats;
mod fountain;
use vkarma_core::live_md;
mod markdown;
mod pdf_engine;
mod spreadsheet;
mod theme;
mod typst_engine;
mod ui;
mod vault;
mod watcher;

use gpui_kit::assets::AllAssets;
use gpui_kit::{
    AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use std::path::PathBuf;

fn linkify_vault_dir(
    dir: &std::path::Path,
    base: &std::path::Path,
    dry_run: bool,
    total_links: &mut usize,
    files_changed: &mut usize,
) -> anyhow::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if matches!(name, "node_modules" | "target") {
                continue;
            }
            linkify_vault_dir(&path, base, dry_run, total_links, files_changed)?;
            continue;
        }
        let is_mdx = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mdx"));
        let is_md = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md"));
        if !(is_md || is_mdx) {
            continue;
        }

        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (rewritten, converted) = vkarma_core::live_md::linkify_markdown_document(&raw, is_mdx);
        if converted > 0 && rewritten != raw {
            let rel = path.strip_prefix(base).unwrap_or(&path);
            println!("{}: {} URL(s)", rel.display(), converted);
            if !dry_run {
                vkarma_core::fs_util::atomic_write_string(&path, &rewritten)?;
            }
            *total_links += converted;
            *files_changed += 1;
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--linkify-vault") {
        let dry_run = args.iter().any(|a| a == "--dry-run");
        let explicit_dir = args
            .iter()
            .find(|a| !a.starts_with('-'))
            .map(PathBuf::from);
        let root = explicit_dir.unwrap_or_else(|| {
            let cfg = config::AppConfig::load();
            cfg.last_workspace
                .filter(|p| p.is_dir())
                .unwrap_or_else(config::default_workspace_path)
        });
        let mut total_links = 0usize;
        let mut files_changed = 0usize;
        if let Err(err) = linkify_vault_dir(&root, &root, dry_run, &mut total_links, &mut files_changed) {
            eprintln!("Linkify vault failed: {err}");
            std::process::exit(1);
        }
        let mode = if dry_run { "Would link" } else { "Linked" };
        println!("{mode} {total_links} URL(s) across {files_changed} file(s)");
        return;
    }

    let initial_target = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|p| p.exists());

    gpui_kit::application()
        .with_assets(AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::register_custom_languages();
            theme::apply_kanagawa_dragon_theme(cx);
            ui::register_keybindings(cx);

            let bounds = Bounds::centered(None, size(px(1520.), px(940.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("VKarma".into()),
                    ..Default::default()
                }),
                app_id: Some("vkarma".to_string()),
                ..Default::default()
            };

            let arg = initial_target.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("VKarma");
                cx.new(|cx| ui::VKarmaApp::new(arg.clone(), window, cx))
            })
            .expect("failed to open VKarma window");
        });
}
