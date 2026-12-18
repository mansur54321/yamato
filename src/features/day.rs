//! Service links, account limits and seven local calendar days of agent activity.

mod limits;

use std::cell::Cell;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, NaiveDate};
use gtk::{gdk, gio, glib, pango, prelude::*};
use serde::Deserialize;

use super::agenda::{Agenda, dates};
use crate::app::Shell;
use crate::panel::{Panel, Placement};
use crate::util;
use crate::widgets::Reveal;

#[derive(Deserialize)]
struct Service {
    name: String,
    hint: String,
    icon: String,
    url: String,
}

#[derive(Deserialize)]
struct Links {
    services: Vec<Service>,
}

fn services() -> Vec<Service> {
    std::fs::read_to_string(util::config_dir().join("services.toml"))
        .ok()
        .and_then(|s| toml::from_str::<Links>(&s).ok())
        .map(|links| {
            links
                .services
                .into_iter()
                .filter(|s| !s.name.is_empty() && (s.url.starts_with("https://") || s.url.starts_with("http://")))
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Unit {
    Tokens,
    Sessions,
    Unavailable,
}

#[derive(Deserialize)]
struct Agent {
    name: String,
    note: String,
    unit: Unit,
    values: [u64; 7],
}

#[derive(Deserialize)]
struct Week {
    days: [NaiveDate; 7],
    agents: Vec<Agent>,
}

impl Week {
    fn load() -> Option<Self> {
        let proc = Command::new("timeout")
            .args(["30s", "python3", "-I", "-B", "-c", include_str!("../../scripts/agent_usage.py")])
            .output()
            .ok()?;
        if !proc.status.success() {
            return None;
        }
        serde_json::from_slice(&proc.stdout).ok()
    }

    fn series(&self, agent: Option<usize>) -> [u64; 7] {
        if let Some(i) = agent {
            return self.agents[i].values;
        }
        std::array::from_fn(|day| self.agents.iter().filter(|a| a.unit == Unit::Tokens).map(|a| a.values[day]).sum())
    }
}

pub fn init(shell: &Shell) {
    shell.register_panel("day", build);
    shell.register_command("day", "[next|status]  services and local agent activity", |s, args| match args {
        [] => s.toggle_panel("day").map(|_| String::new()),
        [verb] if verb == "next" => {
            let agenda = s.get::<Agenda>().ok_or(t!("No calendar"))?;
            Ok(countdown(&agenda, Local::now()))
        }
        [verb] if verb == "status" => Ok(format!("services: {}", services().len())),
        _ => Err("usage: day [next|status]".into()),
    });
}

// Kept for the existing lock screen. No calendar data is loaded by the day panel.
fn countdown(agenda: &Agenda, now: DateTime<Local>) -> String {
    let Some(next) = agenda.next_up(now).filter(|e| !e.stale) else { return String::new() };
    let minutes = ((next.at - now).num_seconds() + 59).max(0) / 60;
    if minutes > 180 {
        return String::new();
    }
    match (next.glyph == "予", minutes) {
        (true, 0) => t!("Event now").to_owned(),
        (false, 0) => t!("Task now").to_owned(),
        (true, _) => t!("Event in {} min", minutes),
        (false, _) => t!("Task in {} min", minutes),
    }
}

pub fn button(shell: &Shell) -> gtk::Button {
    let button = gtk::Button::builder()
        .child(&util::icon("space_dashboard"))
        .css_classes(["mi-action", "day-shortcut"])
        .tooltip_text(t!("My day · Ctrl+Super+D"))
        .build();
    shell.anchor_panel("day", &button);
    let s = shell.clone();
    util::on_press(&button, move || {
        let _ = s.toggle_panel("day");
    });
    util::set_pointer(&button);
    button
}

fn text(value: &str, class: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(value)
        .xalign(0.)
        .css_classes([class])
        .ellipsize(pango::EllipsizeMode::End)
        .single_line_mode(true)
        .build()
}

fn column(class: &str) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes([class]).build()
}

fn compact(v: u64) -> String {
    let local = |number: String| number.replace('.', tc!("decimal separator", "."));
    match v {
        0..=999 => v.to_string(),
        1000..=999_949 => tc!("number, thousands", "{}K", local(format!("{:.1}", v as f64 / 1000.))),
        _ => tc!("number, millions", "{}M", local(format!("{:.2}", v as f64 / 1e6))),
    }
}

fn service_list(shell: &Shell, list: Vec<Service>) -> gtk::Box {
    let root = column("day-services");
    root.append(&text(t!("Services"), "day-title"));
    for service in list {
        let row = gtk::Box::builder().spacing(13).build();
        let symbol = util::icon(&service.icon);
        symbol.set_valign(gtk::Align::Center);
        symbol.add_css_class("day-service-symbol");
        row.append(&symbol);
        let labels = column("day-labels");
        labels.set_hexpand(true);
        labels.set_valign(gtk::Align::Center);
        labels.append(&text(&service.name, "day-service-label"));
        labels.append(&text(&service.hint, "day-note"));
        row.append(&labels);
        row.append(&util::icon("north_east"));
        let button = gtk::Button::builder()
            .css_classes(["day-service"])
            .child(&row)
            .tooltip_text(&service.url)
            .vexpand(true)
            .build();
        util::set_pointer(&button);
        let s = shell.clone();
        button.connect_clicked(move |_| {
            let _ = s.close_panel("day");
            util::open_uri(&service.url);
        });
        root.append(&button);
    }
    root
}

fn ink(agent: &Agent) -> gdk::RGBA {
    let hex = match agent.name.as_str() {
        "Codex" => "#54cbb6",
        "Claude Code" => "#ee9275",
        "OpenCode" => "#ab98ef",
        "Antigravity" => "#70acf0",
        _ => "#e2bc6b",
    };
    gdk::RGBA::parse(hex).unwrap()
}

fn bar(week: &Week, index: usize, filter: Option<usize>, peak: u64) -> gtk::DrawingArea {
    let bands: Vec<_> = week
        .agents
        .iter()
        .enumerate()
        .filter(|(i, a)| filter.map_or(a.unit == Unit::Tokens, |at| at == *i))
        .map(|(_, a)| (a.values[index], ink(a)))
        .collect();
    let graph = gtk::DrawingArea::builder().content_height(90).content_width(30).halign(gtk::Align::Center).build();
    graph.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let mut top = h;
        for (value, color) in &bands {
            if *value == 0 {
                continue;
            }
            let height = h * *value as f64 / peak.max(1) as f64;
            top -= height;
            cr.set_source_rgb(color.red() as f64, color.green() as f64, color.blue() as f64);
            cr.rectangle(0., top, w, height);
            let _ = cr.fill();
        }
    });
    graph
}

fn cell(value: &str, class: &str) -> gtk::Label {
    let label = text(value, class);
    label.set_width_request(92);
    label.set_xalign(1.);
    label
}

fn update_chart(root: &gtk::Box, data: Rc<Week>, filter: Option<usize>, day: usize) {
    while let Some(child) = root.first_child() {
        root.remove(&child);
    }
    let series = data.series(filter);
    let total: u64 = series.iter().sum();
    let peak = series.iter().copied().max().unwrap_or(0);
    let selected = filter.map(|i| &data.agents[i]);
    let sessions = selected.is_some_and(|a| a.unit == Unit::Sessions);
    let title = selected.map_or(t!("All agents"), |a| &a.name);
    let units =
        if sessions { t!("sessions over 7 days") } else { t!("output tokens over 7 days") };
    let summary = gtk::Box::builder().spacing(8).build();
    let label = text(title, "day-title");
    label.set_hexpand(true);
    if selected.is_some() {
        let reset = gtk::Button::builder()
            .css_classes(["icon-button"])
            .tooltip_text(t!("Show all agents"))
            .child(&util::icon("arrow_back"))
            .build();
        let (chart, week) = (root.downgrade(), data.clone());
        reset.connect_clicked(move |_| {
            if let Some(root) = chart.upgrade() {
                update_chart(&root, week.clone(), None, day);
            }
        });
        util::set_pointer(&reset);
        summary.append(&reset);
    }
    summary.append(&label);
    let available = sessions || data.agents.iter().any(|a| a.unit == Unit::Tokens);
    let formatted = if available { compact(total) } else { "—".into() };
    summary.append(&text(&formatted, "day-total"));
    root.append(&summary);
    let sub = text(units, "day-note");
    sub.set_xalign(1.);
    root.append(&sub);
    let bars = gtk::Box::builder().spacing(4).homogeneous(true).css_classes(["day-bars"]).build();
    for (i, d) in data.days.iter().enumerate() {
        let row = column("day-bar");
        row.append(&bar(&data, i, filter, peak));
        row.append(&gtk::Label::builder().label(format!("{} {}", dates::weekday_short(*d), d.day())).build());
        let amount =
            if sessions { tn!(series[i], "{} session", "{} sessions") } else { tn!(series[i], "{} token", "{} tokens") };
        let tip = format!("{} · {amount}", dates::long_date(*d));
        let button = gtk::Button::builder().child(&row).tooltip_text(&tip).css_classes(["day-pick"]).build();
        util::set_pointer(&button);
        super::power::set_class(&button, "selected", day == i);
        let (chart, week) = (root.downgrade(), data.clone());
        button.connect_clicked(move |_| {
            if let Some(root) = chart.upgrade() {
                update_chart(&root, week.clone(), filter, i);
            }
        });
        bars.append(&button);
    }
    root.append(&bars);
    let header = gtk::Box::builder().css_classes(["day-table-head"]).build();
    let agent = text(t!("Agent"), "day-note");
    agent.set_hexpand(true);
    header.append(&agent);
    let date = if day == 6 { t!("Today").to_owned() } else { dates::short_date(data.days[day]) };
    header.append(&cell(&date, "day-note"));
    header.append(&cell(t!("7 days"), "day-note"));
    root.append(&header);
    for (i, a) in data.agents.iter().enumerate() {
        let row = gtk::Box::builder().spacing(9).build();
        let dot = gtk::DrawingArea::builder().content_width(9).content_height(9).valign(gtk::Align::Center).build();
        let color = ink(a);
        dot.set_draw_func(move |_, cr, _, _| {
            cr.set_source_rgb(color.red() as f64, color.green() as f64, color.blue() as f64);
            cr.arc(4.5, 4.5, 4., 0., std::f64::consts::TAU);
            let _ = cr.fill();
        });
        row.append(&dot);
        let name = text(&a.name, "day-agent-label");
        name.set_hexpand(true);
        row.append(&name);
        let show = |v| match a.unit {
            Unit::Tokens => compact(v),
            Unit::Sessions => tn!(v, "{} session", "{} sessions"),
            Unit::Unavailable => "—".to_owned(),
        };
        let week_total: u64 = a.values.iter().sum();
        row.append(&cell(&show(a.values[day]), "day-value"));
        row.append(&cell(&show(week_total), "day-value"));
        let button = gtk::Button::builder().child(&row).css_classes(["day-agent"]).build();
        let reset = filter == Some(i);
        if a.unit == Unit::Unavailable {
            button.set_tooltip_text(Some(&a.note));
            button.set_sensitive(false);
        } else {
            let action = if reset { t!("Show all") } else { t!("Show on the chart") };
            button.set_tooltip_text(Some(&t!(
                "{}\n{} · {} over 7 days\n{}",
                a.note,
                a.values[day],
                week_total,
                action
            )));
            util::set_pointer(&button);
            super::power::set_class(&button, "selected", reset);
            let (chart, week) = (root.downgrade(), data.clone());
            button.connect_clicked(move |_| {
                if let Some(root) = chart.upgrade() {
                    update_chart(&root, week.clone(), (!reset).then_some(i), day);
                }
            });
        }
        root.append(&button);
    }
}

fn build(shell: &Shell) -> Panel {
    let root = column("day-view");
    let header = gtk::Box::builder().spacing(10).css_classes(["day-head"]).build();
    header.append(&util::icon("space_dashboard"));
    let title = text(t!("My day"), "day-title");
    title.set_hexpand(true);
    header.append(&title);
    let date = text("", "day-note");
    header.append(&date);
    let refresh = gtk::Button::builder()
        .child(&util::icon("refresh"))
        .css_classes(["icon-button"])
        .tooltip_text(t!("Refresh quotas and statistics"))
        .build();
    let close = gtk::Button::builder()
        .child(&util::icon("close"))
        .css_classes(["icon-button"])
        .tooltip_text(t!("Close · Esc"))
        .build();
    util::set_pointer(&refresh);
    util::set_pointer(&close);
    header.append(&refresh);
    header.append(&close);
    root.append(&header);
    let columns = gtk::Box::builder().spacing(16).build();
    let side = column("day-side");
    let limits = column("day-limits");
    limits.append(&text(t!("Remaining quota"), "day-title"));
    limits.append(&text(t!("Checking limits…"), "day-note"));
    side.append(&limits);
    let links = services();
    if !links.is_empty() {
        side.append(&service_list(shell, links));
    }
    columns.append(&side);
    let chart = column("day-chart");
    chart.set_hexpand(true);
    let loading = text(t!("Gathering statistics…"), "day-note");
    loading.set_valign(gtk::Align::Center);
    loading.set_vexpand(true);
    loading.set_xalign(0.5);
    chart.append(&loading);
    columns.append(&chart);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&columns)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .vexpand(true)
        .build();
    root.append(&scroll);

    let panel = Panel::new(shell, "day", Placement::Center, Reveal::Fade, &root);
    let p = panel.clone();
    close.connect_clicked(move |_| p.close());
    let last = Rc::new(Cell::new(None::<(NaiveDate, Instant)>));
    let reload = {
        let (button, card, quotas) = (refresh.downgrade(), chart.downgrade(), limits.downgrade());
        let last = last.clone();
        move || {
            let Some(button) = button.upgrade().filter(|b| b.is_sensitive()) else { return };
            button.set_sensitive(false);
            button.set_child(Some(&util::spinner()));
            let (card, last) = (card.clone(), last.clone());
            let pending = glib::spawn_future_local(limits::refresh(quotas.clone()));
            glib::spawn_future_local(async move {
                let stats = gio::spawn_blocking(Week::load).await.ok().flatten();
                let Some(chart) = card.upgrade() else { return };
                if let Some(week) = stats {
                    last.set(Some((week.days[6], Instant::now())));
                    update_chart(&chart, Rc::new(week), None, 6);
                } else {
                    last.set(None);
                    while let Some(child) = chart.first_child() {
                        chart.remove(&child);
                    }
                    chart.append(&text(t!("Could not read the statistics. Press ↻ to retry."), "day-note"));
                }
                let _ = pending.await;
                button.set_sensitive(true);
                button.set_child(Some(&util::icon("refresh")));
            });
        }
    };
    let fetch = reload.clone();
    refresh.connect_clicked(move |_| fetch());
    let s = shell.clone();
    panel.connect_opened(move || {
        let (w, h) = s.focused_monitor().map_or((1920, 1080), |m| (m.geometry().width(), m.geometry().height()));
        let narrow = w < 930;
        columns.set_orientation(if narrow { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        root.set_size_request((w - 90).clamp(340, 908), (h - 132).clamp(345, 570));
        scroll.set_max_content_height((h - 188).clamp(270, 516));
        scroll.vadjustment().set_value(0.);
        let now = Local::now().date_naive();
        date.set_label(&format!("{} · {}", dates::weekday(now), dates::long_date(now)));
        if !last.get().is_some_and(|(d, t)| d == now && t.elapsed() < Duration::from_secs(30)) {
            reload();
        }
    });
    panel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_russian_units() {
        crate::i18n::with_lang("ru", || {
            assert_eq!(compact(12600), "12,6 тыс.");
            assert_eq!(compact(1_235_800), "1,24 млн");
            assert_eq!(compact(999_949), "999,9 тыс.");
        });
        assert_eq!(compact(999), "999");
        assert_eq!(compact(12600), "12.6K");
        assert_eq!(compact(1_235_800), "1.24M");
    }

    #[test]
    fn session_counts_do_not_inflate_token_totals() {
        let entry = |unit, n| Agent { name: String::new(), note: String::new(), unit, values: [n; 7] };
        let w = Week {
            days: [NaiveDate::default(); 7],
            agents: vec![
                entry(Unit::Tokens, 7),
                entry(Unit::Sessions, 3),
                entry(Unit::Unavailable, 0),
                entry(Unit::Tokens, 8),
            ],
        };
        assert_eq!(w.series(None), [15; 7]);
        assert_eq!(w.series(Some(1)), [3; 7]);
    }
}
