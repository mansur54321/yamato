use super::*;
use crate::features::{
    bluetooth::Bluetooth,
    network::{Link, Network, Status},
    rail::desktop,
    sidebar_right::Timers,
    system::Stats,
    tray,
    wallpaper,
};

fn column(class: &str) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes([class]).build()
}

fn button(icon: &str, hint: &str) -> gtk::Button {
    let b = gtk::Button::builder().child(&util::icon(icon)).tooltip_text(hint).css_classes(["icon-button"]).build();
    util::set_pointer(&b);
    b.update_property(&[gtk::accessible::Property::Label(hint)]);
    b
}

fn link(shell: &Shell, icon: &str, text: &str, name: &'static str) -> gtk::Button {
    let b = button(icon, text);
    let s = shell.clone();
    b.connect_clicked(move |_| {
        if let Err(e) = s.open_panel(name) {
            log::warn!("controls: {e}");
        }
    });
    b
}

fn status_link(shell: &Shell, icon: &str, title: &str, name: &'static str) -> (gtk::Button, gtk::Label, gtk::Label) {
    let b = link(shell, icon, title, name);
    let line = gtk::Box::builder().spacing(8).build();
    let text = column("control-caption");
    let caption = gtk::Label::builder()
        .xalign(0.)
        .css_classes(["control-state"])
        .hexpand(true)
        .max_width_chars(1)
        .ellipsize(pango::EllipsizeMode::End)
        .single_line_mode(true)
        .label(t!("No connection"))
        .build();
    text.append(&gtk::Label::builder().label(title).xalign(0.).build());
    text.append(&caption);
    let symbol = util::icon(icon);
    line.append(&symbol);
    line.append(&text);
    b.set_child(Some(&line));
    b.set_css_classes(&["control-link"]);
    (b, caption, symbol)
}

fn connections(shell: &Shell) -> (gtk::Box, gtk::Button, gtk::Button, gtk::Button) {
    let links = gtk::Box::builder().homogeneous(true).css_classes(["control-links"]).build();
    let (net, detail, link) = status_link(shell, "language", t!("Network"), "network");
    let (bt, state, _) = status_link(shell, "bluetooth", "Bluetooth", "bluetooth");
    let (vpn, tunnels, shield) = status_link(shell, "shield", "VPN", "vpn");
    for b in [&net, &bt, &vpn] {
        links.append(b);
    }

    if let Some(network) = shell.get::<Network>() {
        let (net_w, vpn_w) = (net.downgrade(), vpn.downgrade());
        let render = move |s: &crate::features::network::NetState| {
            let (Some(net), Some(vpn)) = (net_w.upgrade(), vpn_w.upgrade()) else { return glib::ControlFlow::Break };
            let text = match s.status() {
                Status::Offline => t!("Offline"),
                Status::Connecting => t!("Connecting"),
                Status::Limited => t!("Local only"),
                Status::Online => match s.primary.as_ref().map(|p| &p.link) {
                    Some(Link::Wifi { ssid, .. }) => ssid,
                    Some(Link::Wired { .. }) => "Ethernet",
                    _ => tc!("controls", "Online"),
                },
            };
            detail.set_label(text);
            link.set_label(crate::features::network::link_icon(s));
            net.set_tooltip_text(Some(&t!("Network · {}", text)));
            power::set_class(&net, "online", s.status() == Status::Online);
            let count = s.tunnels().count();
            shield.set_label(if count > 0 { "shield_lock" } else { "shield" });
            let info = if !s.available {
                t!("No connection").into()
            } else if count == 0 {
                tc!("vpn", "Disconnected").into()
            } else {
                t!("Tunnels · {}", count)
            };
            tunnels.set_label(&info);
            power::set_class(&vpn, "online", count > 0);
            glib::ControlFlow::Continue
        };
        let on_map = render.clone();
        let net_svc = network.clone();
        links.connect_map(move |_| {
            on_map(&net_svc.state());
        });
        let links_w = links.downgrade();
        network.subscribe(move |s| {
            let Some(l) = links_w.upgrade() else { return glib::ControlFlow::Break };
            if !l.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            render(s)
        });
    }
    if let Some(service) = shell.get::<Bluetooth>() {
        let weak = bt.downgrade();
        let render = move |s: &crate::features::bluetooth::State| {
            let Some(button) = weak.upgrade() else { return glib::ControlFlow::Break };
            let n = s.devices.iter().filter(|d| d.connected).count();
            let detail = if !s.available {
                t!("No adapter").into()
            } else if n > 0 {
                t!("Devices · {}", n)
            } else {
                on_off(s.powered).to_string()
            };
            state.set_label(&detail);
            button.set_visible(s.available);
            button.set_tooltip_text(Some(&format!("Bluetooth · {detail}")));
            power::set_class(&button, "online", s.powered);
            glib::ControlFlow::Continue
        };
        let on_map = render.clone();
        let bt_svc = service.clone();
        render(&service.state());
        links.connect_map(move |_| {
            on_map(&bt_svc.state());
        });
        let links_w = links.downgrade();
        service.subscribe(move |s| {
            let Some(l) = links_w.upgrade() else { return glib::ControlFlow::Break };
            if !l.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            render(s)
        });
    }
    (links, net, bt, vpn)
}

fn levels(shell: &Shell, main: &gtk::Box) {
    let sliders = column("control-levels");
    let add = |lead: &gtk::Widget, title: &str, slider: &Slider, pct: &gtk::Label, next: gtk::Button| {
        let row = gtk::Box::builder().spacing(8).css_classes(["control-level"]).build();
        slider.add_css_class("control-scale");
        slider.set_hexpand(true);
        slider.update_property(&[gtk::accessible::Property::Label(title)]);
        pct.add_css_class("control-value");
        pct.set_width_chars(4);
        pct.set_xalign(1.);
        row.append(lead);
        row.append(slider);
        row.append(pct);
        row.append(&next);
        sliders.append(&row);
        row
    };
    if let Some(audio) = shell.get::<Audio>() {
        let vol = crate::features::audio::output_slider();
        let readout = gtk::Label::new(None);
        let mute = button("volume_up", t!("Mute"));
        let icon = mute.child().and_downcast::<gtk::Label>().unwrap();
        let mixer = link(shell, "tune", t!("Mixer"), "audio");
        add(mute.upcast_ref(), t!("Volume"), &vol, &readout, mixer);
        let a = audio.clone();
        mute.connect_clicked(move |_| {
            if let Some(d) = a.state().sink() {
                a.set_sink_mute(&d.name, !d.mute);
            }
        });
        let a = audio.clone();
        vol.connect_value(move |v, user| {
            if user && let Some(d) = a.state().sink() {
                a.set_sink_volume(&d.name, v);
            }
        });
        let weak = vol.downgrade();
        let render = move |state: &AudioState| {
            let Some(vol) = weak.upgrade() else { return glib::ControlFlow::Break };
            let sink = state.sink();
            vol.set_sensitive(sink.is_some());
            mute.set_sensitive(sink.is_some());
            if let Some(d) = sink {
                let quiet = d.mute || d.volume < 0.01;
                icon.set_label(if quiet {
                    "volume_off"
                } else if d.volume < 0.5 {
                    "volume_down"
                } else {
                    "volume_up"
                });
                power::set_class(&vol, "muted", d.mute);
                mute.set_tooltip_text(Some(if d.mute {
                    t!("Unmute")
                } else {
                    t!("Mute")
                }));
                vol.set_value(d.volume);
                vol.set_tooltip_text(Some(&d.description));
                readout.set_label(&format!("{:.0}%", d.volume * 100.));
            } else {
                readout.set_label("—");
                vol.set_value(0.);
                vol.set_tooltip_text(Some(t!("No output device")));
            }
            glib::ControlFlow::Continue
        };
        let on_map = render.clone();
        let audio_map = audio.clone();
        sliders.connect_map(move |_| {
            on_map(&audio_map.state());
        });
        let sliders_w = sliders.downgrade();
        audio.connect_changed(move |state| {
            let Some(s) = sliders_w.upgrade() else { return glib::ControlFlow::Break };
            if !s.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            render(state)
        });
    }
    if let Some(screens) = shell.get::<Screens>() {
        let slider = Slider::new(1., power::BRIGHTNESS_STEP as f64 / 100.);
        slider.add_css_class("sun");
        let pct = gtk::Label::new(None);
        let sun = util::icon("light_mode");
        sun.add_css_class("control-sun");
        let light = button("contrast", t!("Light and focus"));
        let open = shell.clone();
        light.connect_clicked(move |_| crate::features::settings::topic(&open, t!("Light and focus")));
        let row = add(sun.upcast_ref(), t!("Brightness"), &slider, &pct, light);
        let (s, d, text) = (shell.clone(), screens.clone(), pct.clone());
        slider.connect_value(move |value, user| {
            if user && let Some(screen) = d.focused(&s) {
                let now = screen.set_percent((value * 100.).round() as i32);
                text.set_label(&format!("{now}%"));
            }
        });
        let s = shell.clone();
        sliders.connect_map(move |_| {
            let screen = screens.focused(&s);
            row.set_visible(screen.is_some());
            if let Some(screen) = screen {
                let percent = screen.percent();
                slider.set_value(percent as f64 / 100.);
                pct.set_label(&format!("{percent}%"));
            }
        });
    }
    main.append(&sliders);
}

fn shortcuts(shell: &Shell) -> gtk::Box {
    let line = gtk::Box::builder().homogeneous(true).spacing(6).build();
    let (focus, left, _) = status_link(shell, "timer", t!("Focus"), "timer");
    let holder = gtk::Box::builder().css_classes(["control-focus"]).build();
    focus.set_hexpand(true);
    holder.append(&focus);
    if let Some(timer) = shell.get::<Timers>() {
        let play = button("play_arrow", t!("Start or pause focus"));
        let icon = play.child().and_downcast::<gtk::Label>().unwrap();
        let t = timer.clone();
        play.connect_clicked(move |_| t.toggle_pomodoro());
        holder.append(&play);
        let (weak, t) = (holder.downgrade(), Rc::downgrade(&timer));
        let sync = move || {
            let (Some(holder), Some(t)) = (weak.upgrade(), t.upgrade()) else { return glib::ControlFlow::Break };
            let (time, running, pause) = t.focus_state();
            power::set_class(&holder, "active", running);
            left.set_label(&format!("{:02}:{:02}", time / 60, time % 60));
            left.set_tooltip_text(Some(if pause { t!("Break") } else { t!("Focus") }));
            icon.set_label(if running { "pause" } else { "play_arrow" });
            glib::ControlFlow::Continue
        };
        let on_map = sync.clone();
        holder.connect_map(move |_| {
            on_map();
        });
        let holder_w = holder.downgrade();
        timer.on_tick(move || {
            let Some(h) = holder_w.upgrade() else { return glib::ControlFlow::Break };
            if !h.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            sync()
        });
    }
    line.append(&holder);
    let (system, load, _) = status_link(shell, "monitoring", t!("System"), "system");
    load.set_max_width_chars(23);
    if let Some(stats) = shell.get::<Stats>() {
        let weak = system.downgrade();
        let render = move |state: &crate::features::system::Load| {
            let Some(button) = weak.upgrade() else { return glib::ControlFlow::Break };
            if button.is_mapped() {
                let mut text = format!("CPU {:.0}%", state.cpu);
                if let Some(gpu) = state.gpu {
                    text += &format!(" · GPU {gpu:.0}%");
                }
                load.set_label(&text);
            }
            glib::ControlFlow::Continue
        };
        let initial = render.clone();
        stats.connect(render);
        system.connect_map(move |_| {
            initial(&stats.load());
        });
    }
    line.append(&system);
    let s = shell.clone();
    line.connect_map(move |_| system.set_visible(!s.on_bar("system")));
    line
}

fn tools(shell: &Shell, name: &'static str, radio: &[Rc<Toggle>]) -> gtk::Box {
    let page = column("control-tools");
    let hero = gtk::Overlay::builder().overflow(gtk::Overflow::Hidden).css_classes(["control-wall"]).build();
    hero.set_vexpand(true);
    hero.add_overlay(&wallpaper::cover(shell));
    let buttons = gtk::Box::builder().css_classes(["control-shade"]).spacing(7).build();
    for (icon, title, target) in [("palette", t!("Styles"), "styles"), ("wallpaper", t!("Wallpaper"), "wallpaper")] {
        let b = link(shell, icon, title, target);
        b.set_label(title);
        b.set_valign(gtk::Align::End);
        buttons.append(&b);
    }
    hero.add_overlay(&buttons);
    page.append(&hero);
    let actions = gtk::Grid::builder().column_homogeneous(true).column_spacing(6).row_spacing(6).build();
    for (i, (glyph, title, panel, cmd)) in [
        ("screenshot_region", t!("Area screenshot"), "", "yamato-shot region"),
        ("videocam", t!("Screen recording"), "recorder", ""),
        ("colorize", t!("Color picker"), "", "hyprpicker -a"),
        ("keyboard", t!("Keys"), "keys", ""),
        ("lock", tc!("action", "Lock"), "", "sh -c 'loginctl lock-session; sleep 1; pidof -q hyprlock || exec yamato-lock'"),
        ("text_snippet", t!("Recognize text"), "", "yamato-ocr"),
    ]
    .into_iter()
    .enumerate()
    {
        let b = if panel.is_empty() {
            let b = button(glyph, title);
            let s = shell.clone();
            b.connect_clicked(move |_| {
                let _ = s.close_panel(name);
                s.spawn(cmd);
            });
            b
        } else {
            link(shell, glyph, title, panel)
        };
        let line = gtk::Box::builder().spacing(10).build();
        line.append(&util::icon(glyph));
        line.append(&gtk::Label::new(Some(title)));
        b.set_child(Some(&line));
        b.set_css_classes(&["control-tool"]);
        actions.attach(&b, i as i32 % 2, i as i32 / 2, 1, 1);
    }
    page.append(&actions);
    let radios = gtk::Box::builder().homogeneous(true).spacing(6).build();
    for t in radio {
        radios.append(&t.button);
    }
    page.append(&radios);
    if let Some(power) = shell.get::<Power>() {
        let profiles = profile_buttons(&power);
        page.append(&profiles);
        let s = shell.clone();
        page.connect_map(move |_| profiles.set_visible(power.has_profiles() && !s.on_bar("energy")));
    }
    page
}

fn profile_buttons(power: &Rc<Power>) -> gtk::Box {
    let profiles = gtk::Box::builder().homogeneous(true).spacing(6).build();
    for ((id, _, _), text) in power::PROFILES.into_iter().zip([t!("Power saver"), t!("Balanced"), t!("Performance")])
    {
        let b = gtk::Button::builder().label(text).css_classes(["qs-profile", "toggle"]).build();
        let p = power.clone();
        b.connect_clicked(move |_| {
            if let Err(e) = p.set_profile(id) {
                log::warn!("power: {e}");
            }
        });
        power::set_class(&b, "on", power.profile() == id);
        let weak = b.downgrade();
        power.connect_profile(move |profile| {
            let Some(b) = weak.upgrade() else { return glib::ControlFlow::Break };
            power::set_class(&b, "on", profile == id);
            glib::ControlFlow::Continue
        });
        profiles.append(&b);
    }
    profiles
}

pub(super) fn energy(shell: &Shell) -> Panel {
    let body = column("control-center");
    body.append(&gtk::Label::builder().label(t!("Power")).xalign(0.).css_classes(["panel-title"]).build());
    if let Some(power) = shell.get::<Power>() {
        let info = gtk::Label::builder().xalign(0.).build();
        let weak = info.downgrade();
        let update = move |state: &BatState| {
            let Some(label) = weak.upgrade() else { return glib::ControlFlow::Break };
            if state.present {
                let kind = if state.state == 4 { t!("Charged") } else if state.charging() { t!("Charging") } else { t!("On battery") };
                label.set_label(&t!("{}%   ·   {}   ·   {} W", format!("{:.0}", state.percent), kind, format!("{:.1}", state.rate)));
            } else {
                label.set_label(t!("On AC power"));
            }
            glib::ControlFlow::Continue
        };
        let on_map = update.clone();
        let power_map = power.clone();
        info.connect_map(move |_| {
            on_map(&power_map.battery());
        });
        let info_w = info.downgrade();
        power.connect_battery(move |state| {
            let Some(label) = info_w.upgrade() else { return glib::ControlFlow::Break };
            if !label.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            update(state)
        });
        body.append(&info);
        let profiles = profile_buttons(&power);
        body.append(&profiles);
        body.connect_map(move |_| profiles.set_visible(power.has_profiles()));
    }
    Panel::new(shell, "energy", Placement::TopRight, Reveal::Down, &body)
}

pub(super) fn build(shell: &Shell, name: &'static str) -> Panel {
    let root = column("control-center");
    let heading = gtk::Box::builder().spacing(5).css_classes(["control-heading"]).build();
    let pages = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeftRight)
        .transition_duration(175)
        .vhomogeneous(false)
        .build();
    let main = column("control-main");
    let tabs = [t!("Controls"), t!("Tools")].map(|label| {
        let tab = gtk::ToggleButton::builder().label(label).css_classes(["control-tab"]).build();
        util::set_pointer(&tab);
        heading.append(&tab);
        tab
    });
    tabs[1].set_group(Some(&tabs[0]));
    heading.append(&gtk::Box::builder().hexpand(true).build());
    for (panel, icon, tip) in [
        ("settings", "settings", t!("Settings")),
        ("session", "power_settings_new", t!("Session menu")),
    ] {
        heading.append(&link(shell, icon, tip, panel));
    }
    root.append(&heading);
    let notifications = link(shell, "notifications", t!("Notifications"), "notifications");
    heading.insert_child_after(&notifications, Some(&tabs[1]));
    let s = shell.clone();
    heading.connect_map(move |_| notifications.set_visible(!s.on_bar("notifications")));
    let tray_slot = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .visible(false)
        .build();
    main.append(&tray_slot);
    let media_row = gtk::Box::new(gtk::Orientation::Vertical, 0);
    media_row.set_visible(false);
    main.append(&media_row);
    levels(shell, &main);
    let (links, net, bt, vpn) = connections(shell);
    main.append(&links);

    let mut refresh: Vec<Rc<dyn Fn()>> = Vec::new();
    let mut toggles = Vec::new();
    let mut add = |glyph, name| {
        let t = Rc::new(Toggle::new(glyph, name));
        toggles.push(t.clone());
        t
    };
    wifi(add("wifi", "Wi-Fi"), shell);
    bluetooth(add("bluetooth", "Bluetooth"), shell);
    mic(add("mic", t!("Microphone")), shell);
    awake(add("coffee", t!("Keep awake")));
    refresh.push(night::toggle(add("bedtime", t!("Night light")), shell));
    if shell.niri().backend() == Backend::Hyprland {
        refresh.push(game(add("sports_esports", t!("Game")), shell));
    }
    if glib::find_program_in_path("warp-cli").is_some() {
        refresh.push(warp(add("cloud", "WARP")));
    }
    let modes = gtk::Box::builder().spacing(6).homogeneous(true).css_classes(["control-modes"]).build();
    for t in &toggles[2..] {
        t.caption.set_visible(false);
        modes.append(&t.button);
    }
    main.append(&modes);
    main.append(&shortcuts(shell));
    pages.add_named(&main, Some("home"));
    pages.add_named(&tools(shell, name, &toggles[..2]), Some("tools"));
    for (tab, page) in tabs.iter().zip(["home", "tools"]) {
        let weak = pages.downgrade();
        tab.connect_toggled(move |button| {
            if button.is_active()
                && let Some(pages) = weak.upgrade()
            {
                pages.set_visible_child_name(page);
            }
        });
    }
    tabs[0].set_active(true);
    root.append(&pages);
    let placement = if shell.style().meta().rail { Placement::TopLeft } else { Placement::TopRight };
    let panel = Panel::new(shell, name, placement, Reveal::Down, &root);
    let (s, tray_open, media_open) = (shell.clone(), tray_slot.clone(), media_row.clone());
    panel.connect_opened(move || {
        while let Some(c) = media_open.first_child() {
            media_open.remove(&c);
        }
        if !s.on_bar("media") {
            let player = desktop::player(&s, true);
            player.add_css_class("control-player");
            media_open.append(&player);
            media_open.set_visible(true);
        } else {
            media_open.set_visible(false);
        }
        tray_open.set_child(gtk::Widget::NONE);
        if !s.on_bar("tray")
            && let Some(monitor) = s.focused_monitor()
        {
            let tray = tray::tray(&s, &monitor);
            tray.add_css_class("control-tray");
            let show = tray.is_visible();
            tray_open.set_child(Some(&tray));
            tray_open.set_visible(show);
        } else {
            tray_open.set_visible(false);
        }
        net.set_visible(!s.on_bar("network"));
        vpn.set_visible(!s.on_bar("vpn"));
        links.set_visible(net.is_visible() || bt.is_visible() || vpn.is_visible());
        let _keep = &toggles;
        tabs[0].set_active(true);
        tabs[0].grab_focus();
        for f in &refresh {
            f();
        }
    });
    panel.connect_hidden(move || {
        tray_slot.set_child(gtk::Widget::NONE);
        while let Some(c) = media_row.first_child() {
            media_row.remove(&c);
        }
        util::trim_heap();
    });
    panel
}
