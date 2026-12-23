//! `LUDOXIDE_MEM_LOG=<file>`: every 30 s, one line about memory: the
//! process's private memory, the pictures on the graphics card and what each
//! picture loader keeps, and the background videos. For finding leaks.

use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn mb(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

/// Called every frame; writes a line every 30 s (`extra`: more counts).
pub fn tick(ctx: &egui::Context, extra: impl FnOnce() -> String) {
    static FILE: std::sync::OnceLock<Option<Mutex<(std::fs::File, Instant, Option<Instant>)>>> = std::sync::OnceLock::new();
    let Some(file) = FILE.get_or_init(|| {
        let path = std::env::var_os("LUDOXIDE_MEM_LOG")?;
        let f = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        Some(Mutex::new((f, Instant::now(), None)))
    }) else {
        return;
    };
    let mut g = file.lock().unwrap();
    let (f, start, last) = &mut *g;
    ctx.request_repaint_after(Duration::from_secs(30));
    if last.is_some_and(|l| l.elapsed() < Duration::from_secs(30)) {
        return;
    }
    *last = Some(Instant::now());
    let (private, ws) = plat::own_memory().unwrap_or_default();
    let (tex_n, tex_b) = {
        let m = ctx.tex_manager();
        let m = m.read();
        (m.num_allocated(), m.allocated().map(|(_, meta)| meta.bytes_used() as u64).sum::<u64>())
    };
    let loaders = ctx.loaders();
    let short = |id: &str| id.rsplit("::").next().unwrap_or(id).to_string();
    let mut parts = Vec::new();
    for l in loaders.bytes.lock().iter() {
        parts.push(format!("{}={:.1}", short(l.id()), mb(l.byte_size() as u64)));
    }
    for l in loaders.image.lock().iter() {
        parts.push(format!("{}={:.1}", short(l.id()), mb(l.byte_size() as u64)));
    }
    for l in loaders.texture.lock().iter() {
        parts.push(format!("{}={:.1}", short(l.id()), mb(l.byte_size() as u64)));
    }
    let _ = writeln!(
        f,
        "t={:.0}s private={:.1}MB ws={:.1}MB textures={} tex={:.1}MB {} {}",
        start.elapsed().as_secs_f64(),
        mb(private),
        mb(ws),
        tex_n,
        mb(tex_b),
        parts.join(" "),
        extra()
    );
    let _ = f.flush();
}
