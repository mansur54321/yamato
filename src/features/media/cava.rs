//! The media panel's spectrum: cava with raw output, one byte per bar per frame on
//! its stdout, drawn as bars in the text colour. cava runs only while the panel is
//! open and something plays; closing the pipe ends it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

const BARS: usize = 40;
const GAP: f64 = 3.0;
const CONFIG: &str = "\
[general]
framerate = 30
bars = 40
sleep_timer = 0
[input]
method = pulse
source = auto
[output]
method = raw
raw_target = /dev/stdout
data_format = binary
bit_format = 8bit
channels = mono
mono_option = average
";

pub struct Cava {
    area: gtk::DrawingArea,
    levels: Rc<RefCell<[f64; BARS]>>,
    process: Rc<RefCell<Option<gio::Subprocess>>>,
    /// Bumped at each start, so a reader left from the last run stops drawing.
    run: Rc<Cell<u64>>,
}

impl Cava {
    pub fn new() -> Rc<Self> {
        let area = gtk::DrawingArea::builder()
            .css_classes(["media-cava"])
            .hexpand(true)
            .visible(glib::find_program_in_path("cava").is_some())
            .build();
        let levels = Rc::new(RefCell::new([0.0f64; BARS]));
        let l = levels.clone();
        area.set_draw_func(move |area, cr, w, h| {
            let color = area.color();
            let (w, h) = (f64::from(w), f64::from(h));
            let bar = ((w - GAP * (BARS - 1) as f64) / BARS as f64).max(1.0);
            let square = crate::widgets::square_corners();
            let r = if square { 0.0 } else { (bar / 2.0).min(2.5) };
            for (i, &v) in l.borrow().iter().enumerate() {
                // A one-pixel floor keeps the strip readable as a line in silence.
                let norm = (v / 255.0).clamp(0.0, 1.0);
                let height = (norm * h).max(1.5);
                let x = i as f64 * (bar + GAP);
                let y = h - height;
                let alpha = f64::from(color.alpha()) * (0.38 + 0.62 * norm);
                cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), alpha);
                if r > 0.0 && height > r * 2.0 {
                    let pi = std::f64::consts::PI;
                    cr.new_sub_path();
                    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
                    cr.arc(x + bar - r, y + r, r, 1.5 * pi, 2.0 * pi);
                    cr.line_to(x + bar, h);
                    cr.line_to(x, h);
                    cr.close_path();
                } else {
                    cr.rectangle(x, y, bar, height);
                }
                let _ = cr.fill();
            }
        });
        Rc::new(Cava { area, levels, process: Rc::new(RefCell::new(None)), run: Rc::new(Cell::new(0)) })
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn set_running(&self, on: bool) {
        if on == self.process.borrow().is_some() || !self.area.is_visible() {
            return;
        }
        if !on {
            if let Some(p) = self.process.take() {
                p.force_exit();
            }
            self.run.set(self.run.get() + 1);
            *self.levels.borrow_mut() = [0.0; BARS];
            self.area.queue_draw();
            return;
        }
        match spawn() {
            Ok(p) => {
                let run = self.run.get() + 1;
                self.run.set(run);
                if let Some(out) = p.stdout_pipe() {
                    read(
                        out,
                        run,
                        self.run.clone(),
                        self.levels.clone(),
                        self.process.clone(),
                        self.area.downgrade(),
                    );
                }
                *self.process.borrow_mut() = Some(p);
            }
            Err(e) => log::warn!("media: cava: {e}"),
        }
    }
}

fn config_path() -> PathBuf {
    glib::user_runtime_dir().join("yamato-cava.conf")
}

fn spawn() -> Result<gio::Subprocess, glib::Error> {
    let path = config_path();
    std::fs::write(&path, CONFIG).map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string()))?;
    gio::Subprocess::newv(
        &["cava".as_ref(), "-p".as_ref(), path.as_os_str()],
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
}

/// Reads whole frames until cava ends or a newer run takes over; clears `process`
/// on unexpected exit (e.g. PipeWire restart) so the next `set_running(true)` recovers.
fn read(
    out: gio::InputStream,
    run: u64,
    current: Rc<Cell<u64>>,
    levels: Rc<RefCell<[f64; BARS]>>,
    process: Rc<RefCell<Option<gio::Subprocess>>>,
    area: glib::WeakRef<gtk::DrawingArea>,
) {
    glib::spawn_future_local(async move {
        let mut frame = [0u8; BARS];
        loop {
            match out.read_all_future(frame, glib::Priority::DEFAULT).await {
                Ok((buf, n, None)) if n == BARS => frame = buf,
                _ => break,
            }
            let Some(area) = area.upgrade().filter(|_| current.get() == run) else { break };
            // Snappy rise, silky exponential fall so peaks glide smoothly.
            let mut cur = levels.borrow_mut();
            for (dst, &raw) in cur.iter_mut().zip(&frame) {
                let target = f64::from(raw);
                *dst = if target >= *dst { target } else { (*dst * 0.72).max(target) };
            }
            drop(cur);
            area.queue_draw();
        }
        if current.get() == run {
            process.take();
        }
    });
}
