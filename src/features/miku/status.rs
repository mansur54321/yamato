//! System readouts for the split bar. Reuse the system panel's minute of
//! measurements and the same byte counters as the regular network button.

use gtk::{glib, prelude::*};

use super::action;
use crate::features::{
    network::{self, Link, Network, Status},
    power::set_class,
    system::{self, Stats, plot::Metric},
};
use crate::{app::Shell, util};

pub(super) fn resources(shell: &Shell, width: i32) -> gtk::Button {
    let compact = width < 1880;
    let row = gtk::Box::builder().css_classes(["mi-load"]).build();
    let button = action(shell, "system", t!("System monitor"), &row);
    button.add_css_class("mi-telemetry");
    if width < 850 {
        row.append(&util::icon("monitoring"));
        return button;
    }
    let Some(stats) = shell.get::<Stats>() else { return button };
    let mut meters = Vec::new();
    for (metric, tag) in [(Metric::Cpu, "CPU"), (Metric::Gpu, "GPU"), (Metric::Ram, "RAM")] {
        if width < 1000 && metric == Metric::Ram {
            continue;
        }
        let pair = gtk::Box::builder()
            .orientation(if compact { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal })
            .valign(gtk::Align::Center)
            .css_classes(["mi-meter"])
            .build();
        let title = gtk::Label::builder().label(tag).css_classes(["mi-key"]).build();
        let value = gtk::Label::builder().css_classes(["mi-reading"]).build();
        pair.append(&title);
        pair.append(&value);
        let graph = (width >= 2300 && metric != Metric::Ram).then(|| {
            let graph = system::plot::Sparkline::new(stats.clone(), metric, 38, 18);
            graph.set_valign(gtk::Align::Center);
            graph.add_css_class("mi-plot");
            pair.append(&graph);
            graph
        });
        row.append(&pair);
        meters.push((metric, pair.downgrade(), value.downgrade(), graph.map(|a| a.downgrade())));
    }
    let stats_tip = stats.clone();
    button.set_has_tooltip(true);
    button.connect_query_tooltip(move |_, _, _, _, tip| {
        let sample = stats_tip.load();
        let mut lines = vec![t!("Processor  {}%", format!("{:.0}", sample.cpu))];
        if let Some(gpu) = sample.gpu {
            let temp = sample.gpu_temp.map_or(String::new(), |t| format!("  ·  {t:.0} °C"));
            lines.push(t!("Graphics card  {}%", format!("{gpu:.0}")) + &temp);
        }
        if let Some((used, total)) = sample.vram_mib {
            lines.push(t!("Video memory  {} / {} MiB", used, total));
        }
        let mem = sample.mem;
        for (name, used, total) in
            [(t!("Memory"), mem.used, mem.total), (t!("Swap"), mem.swap_used, mem.swap_total)]
        {
            if total > 0 {
                lines.push(format!("{name}  {} / {}", system::stats::size(used), system::stats::size(total)));
            }
        }
        tip.set_text(Some(&lines.join("\n")));
        true
    });
    let weak = button.downgrade();
    let update = move |sample: &system::Load| {
        let Some(_button) = weak.upgrade() else { return glib::ControlFlow::Break };
        for (metric, group, label, graph) in &meters {
            let (Some(group), Some(label)) = (group.upgrade(), label.upgrade()) else { continue };
            let reading = metric.percent(*sample);
            if group.is_visible() != reading.is_some() {
                group.set_visible(reading.is_some());
            }
            if let Some(v) = reading {
                let text = format!("{:.0}%", v.clamp(0., 100.));
                if label.label() != text {
                    label.set_label(&text);
                }
                set_class(&group, "hot", v >= 90.);
                if let Some(graph) = graph.as_ref().and_then(glib::WeakRef::upgrade) {
                    graph.queue_draw();
                }
            }
        }
        glib::ControlFlow::Continue
    };
    update(&stats.load());
    stats.connect(update);
    button
}

pub(super) fn network(shell: &Shell, width: i32) -> gtk::Button {
    let row = gtk::Box::builder().css_classes(["mi-link"]).build();
    let glyph = util::icon("language");
    row.append(&glyph);
    let button = action(shell, "network", t!("Network"), &row);
    button.add_css_class("mi-telemetry");
    if width >= 850 {
        let rates = gtk::Box::builder()
            .orientation(if width < 1880 { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal })
            .valign(gtk::Align::Center)
            .css_classes(["mi-rates"])
            .build();
        let [down, up] = ["south", "north"].map(|name| {
            let pair = gtk::Box::builder().css_classes(["mi-rate"]).build();
            let value = gtk::Label::builder().label("—").xalign(0.32).css_classes(["mi-reading"]).build();
            pair.append(&util::icon(name));
            pair.append(&value);
            rates.append(&pair);
            value
        });
        row.append(&rates);
        network::bind_rates(&button, down, up);
    }
    let weak = button.downgrade();
    if let Some(net) = shell.get::<Network>() {
        net.subscribe(move |state| {
            let Some(button) = weak.upgrade() else { return glib::ControlFlow::Break };
            let kind = match (state.status(), state.primary.as_ref().map(|p| &p.link)) {
                (Status::Connecting, _) => t!("Connecting"),
                (Status::Limited, _) => t!("Local network"),
                (Status::Offline, _) => t!("No network"),
                (_, Some(Link::Wifi { .. })) => "Wi-Fi",
                (_, Some(Link::Wired { .. })) => "Ethernet",
                _ => t!("Internet"),
            };
            glyph.set_label(network::link_icon(state));
            let rates =
                if width >= 850 { t!("\n↓ Download   ↑ Upload   ·   KB/s, MB/s, GB/s") } else { "" };
            button.set_tooltip_text(Some(&format!("{kind}{rates}")));
            glib::ControlFlow::Continue
        });
    }
    button
}

pub(super) fn vpn(shell: &Shell) -> gtk::Button {
    let icon = util::icon("shield");
    let button = action(shell, "vpn", "VPN", &icon);
    let weak = button.downgrade();
    if let Some(net) = shell.get::<Network>() {
        net.subscribe(move |state| {
            let Some(button) = weak.upgrade() else { return glib::ControlFlow::Break };
            let count = state.tunnels().count();
            icon.set_label(if count > 0 { "shield_lock" } else { "shield" });
            let tip = if count > 0 {
                t!("VPN  ·  active tunnels — {}", count)
            } else {
                t!("VPN  ·  profiles and connections").to_owned()
            };
            button.set_tooltip_text(Some(&tip));
            glib::ControlFlow::Continue
        });
    }
    button
}
