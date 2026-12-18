//! PulseAudio (or pipewire-pulse) client on the GLib main loop: the default sink and
//! source, all sinks and sources, the playback and the recording streams. Event
//! driven; reconnects with backoff.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;
use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::introspect::{
    Introspector, ServerInfo, SinkInfo, SinkInputInfo, SourceInfo, SourceOutputInfo,
};
use libpulse_binding::context::subscribe::{Facility, InterestMaskSet, Operation as Event};
use libpulse_binding::context::{Context, FlagSet, State};
use libpulse_binding::proplist::{Proplist, properties};
use libpulse_binding::volume::{ChannelVolumes, Volume};
use libpulse_glib_binding::Mainloop;

use crate::util::Subscribers;

/// An output or input device.
#[derive(Clone, Debug)]
pub struct Device {
    pub index: u32,
    pub name: String,
    pub description: String,
    /// The loudest channel; 1.0 is 100 %.
    pub volume: f64,
    pub mute: bool,
    channels: ChannelVolumes,
}

impl PartialEq for Device {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
            && self.name == other.name
            && self.description == other.description
            && (self.volume * 1000.0).round() as i64 == (other.volume * 1000.0).round() as i64
            && self.mute == other.mute
    }
}

impl Device {
    fn new(index: u32, name: Option<&str>, description: Option<&str>, channels: ChannelVolumes, mute: bool) -> Self {
        let name = name.unwrap_or_default().to_owned();
        let description = description.filter(|d| !d.is_empty()).map_or_else(|| name.clone(), str::to_owned);
        Self { index, name, description, volume: fraction(&channels), mute, channels }
    }

    fn from_sink(info: &SinkInfo) -> Self {
        Self::new(info.index, info.name.as_deref(), info.description.as_deref(), info.volume, info.mute)
    }

    fn from_source(info: &SourceInfo) -> Self {
        Self::new(info.index, info.name.as_deref(), info.description.as_deref(), info.volume, info.mute)
    }

    /// Scales all channels so the loudest is at `volume`, keeping the balance.
    fn set_volume(&mut self, volume: f64) -> Option<ChannelVolumes> {
        self.channels = scaled(self.channels, volume)?;
        self.volume = fraction(&self.channels);
        Some(self.channels)
    }

    fn keep_levels(&mut self, old: &Device) {
        (self.volume, self.mute, self.channels) = (old.volume, old.mute, old.channels);
    }
}

/// A playback stream (sink input) or a recording stream (source output).
#[derive(Clone, Debug)]
pub struct Stream {
    pub index: u32,
    pub device_index: u32,
    pub app: String,
    /// Icon name or process binary; it may not exist in the icon theme.
    pub icon: Option<String>,
    /// What is playing, if the app says.
    pub title: String,
    pub corked: bool,
    pub volume: f64,
    pub mute: bool,
    pub writable: bool,
    channels: ChannelVolumes,
}

impl PartialEq for Stream {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
            && self.device_index == other.device_index
            && self.app == other.app
            && self.icon == other.icon
            && self.title == other.title
            && self.corked == other.corked
            && (self.volume * 1000.0).round() as i64 == (other.volume * 1000.0).round() as i64
            && self.mute == other.mute
            && self.writable == other.writable
    }
}

impl Stream {
    /// `None` for streams without a volume (e.g. passthrough).
    fn from_info(info: &SinkInputInfo) -> Option<Self> {
        info.has_volume.then(|| {
            Self {
                corked: info.corked,
                ..Self::new(info.index, info.sink, info.name.as_deref(), &info.proplist, info.volume, info.mute, info.volume_writable)
            }
        })
    }

    fn from_record(info: &SourceOutputInfo) -> Option<Self> {
        info.has_volume.then(|| {
            Self::new(info.index, info.source, info.name.as_deref(), &info.proplist, info.volume, info.mute, info.volume_writable)
        })
    }

    fn new(index: u32, device_index: u32, name: Option<&str>, props: &Proplist, channels: ChannelVolumes, mute: bool, writable: bool) -> Self {
        let prop = |key: &str| props.get_str(key).filter(|s| !s.is_empty());
        let app = prop(properties::APPLICATION_NAME)
            .or_else(|| name.filter(|s| !s.is_empty()).map(str::to_owned))
            .unwrap_or_else(|| "Stream".to_owned());
        Self {
            index,
            device_index,
            app,
            icon: prop(properties::APPLICATION_ICON_NAME).or_else(|| prop(properties::APPLICATION_PROCESS_BINARY)),
            title: prop(properties::MEDIA_NAME).unwrap_or_default(),
            corked: false,
            volume: fraction(&channels),
            mute,
            writable,
            channels,
        }
    }

    fn set_volume(&mut self, volume: f64) -> Option<ChannelVolumes> {
        self.channels = scaled(self.channels, volume)?;
        self.volume = fraction(&self.channels);
        Some(self.channels)
    }

    fn keep_levels(&mut self, old: &Stream) {
        (self.volume, self.mute, self.channels) = (old.volume, old.mute, old.channels);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    pub connected: bool,
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
    /// All sinks, by index.
    pub sinks: Vec<Device>,
    /// The default source.
    pub source: Option<Device>,
    /// All sources except sink monitors, by index.
    pub sources: Vec<Device>,
    /// Playback streams, by index.
    pub streams: Vec<Stream>,
    /// Recording streams, by index.
    pub records: Vec<Stream>,
}

impl AudioState {
    /// Without a session manager PipeWire can advertise the placeholder
    /// @DEFAULT_SINK@ even when the only output is ready.
    pub fn sink(&self) -> Option<&Device> {
        match (self.default_sink.as_deref(), self.sinks.as_slice()) {
            (None | Some("@DEFAULT_SINK@"), [only]) => Some(only),
            (Some(name), _) => self.sinks.iter().find(|s| s.name == name),
            _ => None,
        }
    }
}

pub struct Audio {
    me: Weak<Audio>,
    // Declared before the main loop so it is dropped first.
    context: RefCell<Option<Context>>,
    mainloop: Mainloop,
    state: RefCell<AudioState>,
    last_emitted: RefCell<Option<AudioState>>,
    changed: Subscribers<AudioState>,
    emit_queued: Cell<bool>,
    /// Volume and mute writes not yet acknowledged; replies arriving meanwhile keep
    /// the optimistic levels so the UI does not jump back.
    writes: Cell<u32>,
    /// Levels were kept or a write failed: re-read everything once writes settle.
    stale: Cell<bool>,
    backoff: Cell<u32>,
    retry: RefCell<Option<glib::SourceId>>,
    warned: Cell<bool>,
}

impl Audio {
    pub fn new() -> Option<Rc<Self>> {
        let Some(mainloop) = Mainloop::new(None) else {
            log::warn!("audio: cannot create the PulseAudio main loop");
            return None;
        };
        let audio = Rc::new_cyclic(|me| Audio {
            me: me.clone(),
            context: RefCell::new(None),
            mainloop,
            state: RefCell::default(),
            last_emitted: RefCell::new(None),
            changed: Subscribers::default(),
            emit_queued: Cell::new(false),
            writes: Cell::new(0),
            stale: Cell::new(false),
            backoff: Cell::new(0),
            retry: RefCell::new(None),
            warned: Cell::new(false),
        });
        audio.connect();
        Some(audio)
    }

    pub fn state(&self) -> AudioState {
        self.state.borrow().clone()
    }

    /// Called (from an idle callback) with the new state after every change.
    pub fn connect_changed(&self, f: impl Fn(&AudioState) -> glib::ControlFlow + 'static) {
        self.changed.add(f);
    }

    pub fn set_sink_volume(&self, name: &str, volume: f64) {
        let Some(mut introspect) = self.introspect() else { return };
        let channels = self.state.borrow_mut().sinks.iter_mut().find(|s| s.name == name).and_then(|s| s.set_volume(volume));
        if let Some(channels) = channels {
            introspect.set_sink_volume_by_name(name, &channels, Some(self.ack()));
            self.queue_emit();
        }
    }

    pub fn set_sink_mute(&self, name: &str, mute: bool) {
        let Some(mut introspect) = self.introspect() else { return };
        let found = self.state.borrow_mut().sinks.iter_mut().find(|s| s.name == name).map(|s| s.mute = mute);
        if found.is_some() {
            introspect.set_sink_mute_by_name(name, mute, Some(self.ack()));
            self.queue_emit();
        }
    }

    /// Sets the default source's volume.
    pub fn set_source_volume(&self, volume: f64) {
        let Some(mut introspect) = self.introspect() else { return };
        let mut state = self.state.borrow_mut();
        let Some(source) = state.source.as_mut() else { return };
        let Some(channels) = source.set_volume(volume) else { return };
        let name = source.name.clone();
        drop(state);
        introspect.set_source_volume_by_name(&name, &channels, Some(self.ack()));
        self.queue_emit();
    }

    /// Mutes or unmutes the default source.
    pub fn set_source_mute(&self, mute: bool) {
        let Some(mut introspect) = self.introspect() else { return };
        let mut state = self.state.borrow_mut();
        let Some(source) = state.source.as_mut() else { return };
        source.mute = mute;
        let name = source.name.clone();
        drop(state);
        introspect.set_source_mute_by_name(&name, mute, Some(self.ack()));
        self.queue_emit();
    }

    pub fn set_stream_volume(&self, index: u32, volume: f64) {
        let Some(mut introspect) = self.introspect() else { return };
        let channels = self
            .state
            .borrow_mut()
            .streams
            .iter_mut()
            .find(|s| s.index == index && s.writable)
            .and_then(|s| s.set_volume(volume));
        if let Some(channels) = channels {
            introspect.set_sink_input_volume(index, &channels, Some(self.ack()));
            self.queue_emit();
        }
    }

    pub fn set_stream_mute(&self, index: u32, mute: bool) {
        let Some(mut introspect) = self.introspect() else { return };
        let found = self.state.borrow_mut().streams.iter_mut().find(|s| s.index == index).map(|s| s.mute = mute);
        if found.is_some() {
            introspect.set_sink_input_mute(index, mute, Some(self.ack()));
            self.queue_emit();
        }
    }

    /// Moves a playback stream (sink input) to another output device by name.
    pub fn move_sink_input(&self, index: u32, sink_name: &str) {
        let Some(mut introspect) = self.introspect() else { return };
        introspect.move_sink_input_by_name(index, sink_name, Some(self.ack()));
        self.queue_emit();
    }

    pub fn set_default_sink(&self, name: &str) {
        {
            let Ok(mut context) = self.context.try_borrow_mut() else { return };
            let Some(context) = context.as_mut().filter(|c| c.get_state() == State::Ready) else { return };
            context.set_default_sink(name, |_| {});
        }
        self.state.borrow_mut().default_sink = Some(name.to_owned());
        self.queue_emit();
    }

    pub fn set_default_source(&self, name: &str) {
        {
            let Ok(mut context) = self.context.try_borrow_mut() else { return };
            let Some(context) = context.as_mut().filter(|c| c.get_state() == State::Ready) else { return };
            context.set_default_source(name, |_| {});
        }
        {
            let mut state = self.state.borrow_mut();
            state.default_source = Some(name.to_owned());
            state.source = None;
        }
        self.fetch_source();
        self.queue_emit();
    }

    pub fn set_record_volume(&self, index: u32, volume: f64) {
        let Some(mut introspect) = self.introspect() else { return };
        let channels = self
            .state
            .borrow_mut()
            .records
            .iter_mut()
            .find(|s| s.index == index && s.writable)
            .and_then(|s| s.set_volume(volume));
        if let Some(channels) = channels {
            introspect.set_source_output_volume(index, &channels, Some(self.ack()));
            self.queue_emit();
        }
    }

    pub fn set_record_mute(&self, index: u32, mute: bool) {
        let Some(mut introspect) = self.introspect() else { return };
        let found = self.state.borrow_mut().records.iter_mut().find(|s| s.index == index).map(|s| s.mute = mute);
        if found.is_some() {
            introspect.set_source_output_mute(index, mute, Some(self.ack()));
            self.queue_emit();
        }
    }

    // ---- connection -------------------------------------------------------------

    fn connect(&self) {
        let context = Proplist::new().and_then(|mut props| {
            let _ = props.set_str(properties::APPLICATION_NAME, "yamato");
            let _ = props.set_str(properties::APPLICATION_ID, crate::app::APP_ID);
            Context::new_with_proplist(&self.mainloop, "yamato", &props)
        });
        let Some(mut context) = context else {
            self.lost("cannot create a PulseAudio context");
            return;
        };
        let me = self.me.clone();
        context.set_state_callback(Some(Box::new(move || {
            if let Some(audio) = me.upgrade() {
                audio.on_state();
            }
        })));
        // Reports `Connecting` synchronously, before the context is stored below.
        if let Err(e) = context.connect(None, FlagSet::NOAUTOSPAWN, None) {
            context.set_state_callback(None);
            self.lost(&format!("cannot connect to PulseAudio: {e}"));
            return;
        }
        *self.context.borrow_mut() = Some(context);
    }

    fn on_state(&self) {
        let Ok(context) = self.context.try_borrow() else {
            // Called from inside a context call; look again once it has returned.
            let me = self.me.clone();
            glib::idle_add_local_once(move || {
                if let Some(audio) = me.upgrade() {
                    audio.on_state();
                }
            });
            return;
        };
        let Some(state) = context.as_ref().map(Context::get_state) else { return };
        drop(context);
        match state {
            State::Ready => self.on_ready(),
            State::Failed | State::Terminated => self.lost("PulseAudio connection lost"),
            _ => {}
        }
    }

    fn on_ready(&self) {
        self.backoff.set(0);
        self.writes.set(0);
        self.stale.set(false);
        if self.warned.replace(false) {
            log::info!("audio: connected");
        }
        {
            let mut context = self.context.borrow_mut();
            let Some(context) = context.as_mut() else { return };
            let me = self.me.clone();
            context.set_subscribe_callback(Some(Box::new(move |facility, event, index| {
                if let Some(audio) = me.upgrade() {
                    audio.on_event(facility, event, index);
                }
            })));
            let mask = InterestMaskSet::SINK
                | InterestMaskSet::SOURCE
                | InterestMaskSet::SINK_INPUT
                | InterestMaskSet::SOURCE_OUTPUT
                | InterestMaskSet::SERVER;
            context.subscribe(mask, |_| {});
        }
        self.state.borrow_mut().connected = true;
        self.fetch_server();
        self.fetch_sinks();
        self.fetch_sources();
        self.fetch_streams();
        self.fetch_records();
    }

    /// Forgets the state and schedules a reconnect. The old context is dropped by the
    /// retry, never inside one of its own callbacks.
    fn lost(&self, message: &str) {
        if self.warned.replace(true) {
            log::debug!("audio: {message}");
        } else {
            log::warn!("audio: {message}");
        }
        *self.state.borrow_mut() = AudioState::default();
        self.queue_emit();
        self.schedule_retry();
    }

    fn schedule_retry(&self) {
        if self.retry.borrow().is_some() {
            return;
        }
        let attempt = self.backoff.get();
        self.backoff.set(attempt.saturating_add(1));
        let me = self.me.clone();
        let id = glib::timeout_add_local_once(backoff_delay(attempt), move || {
            let Some(audio) = me.upgrade() else { return };
            audio.retry.take();
            let old = audio.context.take();
            if let Some(mut context) = old {
                context.set_state_callback(None);
                context.set_subscribe_callback(None);
                context.disconnect();
            }
            audio.connect();
        });
        *self.retry.borrow_mut() = Some(id);
    }

    fn introspect(&self) -> Option<Introspector> {
        let context = self.context.try_borrow().ok()?;
        let context = context.as_ref().filter(|c| c.get_state() == State::Ready)?;
        Some(context.introspect())
    }

    /// Completion callback for a write; counts it as in flight until it returns.
    fn ack(&self) -> Box<dyn FnMut(bool)> {
        self.writes.set(self.writes.get() + 1);
        let me = self.me.clone();
        Box::new(move |ok| {
            if let Some(audio) = me.upgrade() {
                audio.on_ack(ok);
            }
        })
    }

    fn on_ack(&self, ok: bool) {
        if !ok {
            self.stale.set(true);
        }
        let writes = self.writes.get().saturating_sub(1);
        self.writes.set(writes);
        if writes == 0 && self.stale.take() {
            self.fetch_sinks();
            self.fetch_source();
            self.fetch_sources();
            self.fetch_streams();
            self.fetch_records();
        }
    }

    /// Whether a reply should keep the optimistic levels.
    fn keep_levels(&self) -> bool {
        let busy = self.writes.get() > 0;
        if busy {
            self.stale.set(true);
        }
        busy
    }

    fn queue_emit(&self) {
        if self.emit_queued.replace(true) {
            return;
        }
        let me = self.me.clone();
        glib::idle_add_local_once(move || {
            let Some(audio) = me.upgrade() else { return };
            audio.emit_queued.set(false);
            let state = audio.state();
            if audio.last_emitted.borrow().as_ref() == Some(&state) {
                return;
            }
            audio.last_emitted.replace(Some(state.clone()));
            audio.changed.emit(&state);
        });
    }

    // ---- events and queries -----------------------------------------------------

    fn on_event(&self, facility: Option<Facility>, event: Option<Event>, index: u32) {
        let removed = event == Some(Event::Removed);
        match facility {
            Some(Facility::Server) => self.fetch_server(),
            Some(Facility::Sink) if removed => {
                let mut state = self.state.borrow_mut();
                let before = state.sinks.len();
                state.sinks.retain(|s| s.index != index);
                let changed = state.sinks.len() != before;
                drop(state);
                if changed {
                    self.queue_emit();
                }
            }
            Some(Facility::Sink) => self.fetch_sink(index),
            Some(Facility::Source) => {
                let mut source_removed = false;
                if removed {
                    let mut state = self.state.borrow_mut();
                    let before = state.sources.len();
                    state.sources.retain(|s| s.index != index);
                    source_removed = state.sources.len() != before;
                } else {
                    self.fetch_source_entry(index);
                }
                let mut state = self.state.borrow_mut();
                let current = state.source.as_ref().map(|s| s.index);
                if removed && current == Some(index) {
                    state.source = None;
                    drop(state);
                    self.queue_emit();
                } else if source_removed {
                    drop(state);
                    self.queue_emit();
                } else if !removed && current.is_none_or(|i| i == index) {
                    drop(state);
                    self.fetch_source();
                }
            }
            Some(Facility::SinkInput) if removed => {
                let mut state = self.state.borrow_mut();
                let before = state.streams.len();
                state.streams.retain(|s| s.index != index);
                let changed = state.streams.len() != before;
                drop(state);
                if changed {
                    self.queue_emit();
                }
            }
            Some(Facility::SinkInput) => self.fetch_stream(index),
            Some(Facility::SourceOutput) if removed => {
                let mut state = self.state.borrow_mut();
                let before = state.records.len();
                state.records.retain(|s| s.index != index);
                let changed = state.records.len() != before;
                drop(state);
                if changed {
                    self.queue_emit();
                }
            }
            Some(Facility::SourceOutput) => self.fetch_record(index),
            _ => {}
        }
    }

    fn fetch_server(&self) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_server_info(move |info| {
            if let Some(audio) = me.upgrade() {
                audio.on_server(info);
            }
        });
    }

    fn on_server(&self, info: &ServerInfo) {
        let sink = info.default_sink_name.as_deref().map(str::to_owned);
        let source = info.default_source_name.as_deref().map(str::to_owned);
        let mut state = self.state.borrow_mut();
        let source_changed = state.default_source != source || state.source.is_none();
        if state.default_sink == sink && !source_changed {
            return;
        }
        state.default_sink = sink;
        if source_changed {
            state.default_source = source;
            state.source = None;
        }
        drop(state);
        if source_changed {
            self.fetch_source();
        }
        self.queue_emit();
    }

    fn fetch_sinks(&self) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_sink_info_list(move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_sink(result);
            }
        });
    }

    fn fetch_sink(&self, index: u32) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_sink_info_by_index(index, move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_sink(result);
            }
        });
    }

    fn on_sink(&self, result: ListResult<&SinkInfo>) {
        match result {
            ListResult::Item(info) => {
                let mut sink = Device::from_sink(info);
                let mut state = self.state.borrow_mut();
                match state.sinks.iter_mut().find(|s| s.index == sink.index) {
                    Some(old) => {
                        if self.keep_levels() {
                            sink.keep_levels(old);
                        }
                        *old = sink;
                    }
                    None => {
                        let at = state.sinks.partition_point(|s| s.index < sink.index);
                        state.sinks.insert(at, sink);
                    }
                }
            }
            ListResult::End => self.queue_emit(),
            ListResult::Error => log::debug!("audio: sink query failed"),
        }
    }

    /// Reads the default source by name.
    fn fetch_source(&self) {
        let Some(name) = self.state.borrow().default_source.clone() else { return };
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_source_info_by_name(&name, move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_source(result);
            }
        });
    }

    fn on_source(&self, result: ListResult<&SourceInfo>) {
        match result {
            ListResult::Item(info) => {
                let mut state = self.state.borrow_mut();
                // The default may have changed while the query was in flight.
                if state.default_source.as_deref() != info.name.as_deref() {
                    return;
                }
                let mut source = Device::from_source(info);
                if let Some(old) = state.source.as_ref().filter(|s| s.index == source.index)
                    && self.keep_levels()
                {
                    source.keep_levels(old);
                }
                state.source = Some(source);
            }
            ListResult::End => self.queue_emit(),
            ListResult::Error => log::debug!("audio: source query failed"),
        }
    }

    fn fetch_sources(&self) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_source_info_list(move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_source_entry(result);
            }
        });
    }

    fn fetch_source_entry(&self, index: u32) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_source_info_by_index(index, move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_source_entry(result);
            }
        });
    }

    /// An entry of the source list; sink monitors are left out.
    fn on_source_entry(&self, result: ListResult<&SourceInfo>) {
        match result {
            ListResult::Item(info) if info.monitor_of_sink.is_none() => {
                let mut source = Device::from_source(info);
                let mut state = self.state.borrow_mut();
                match state.sources.iter_mut().find(|s| s.index == source.index) {
                    Some(old) => {
                        if self.keep_levels() {
                            source.keep_levels(old);
                        }
                        *old = source;
                    }
                    None => {
                        let at = state.sources.partition_point(|s| s.index < source.index);
                        state.sources.insert(at, source);
                    }
                }
            }
            ListResult::Item(_) => {}
            ListResult::End => self.queue_emit(),
            ListResult::Error => log::debug!("audio: source list query failed"),
        }
    }

    fn fetch_records(&self) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_source_output_info_list(move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_record(result);
            }
        });
    }

    fn fetch_record(&self, index: u32) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_source_output_info(index, move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_record(result);
            }
        });
    }

    fn on_record(&self, result: ListResult<&SourceOutputInfo>) {
        match result {
            ListResult::Item(info) => {
                let mut state = self.state.borrow_mut();
                let Some(mut stream) = Stream::from_record(info) else {
                    state.records.retain(|s| s.index != info.index);
                    return;
                };
                match state.records.iter_mut().find(|s| s.index == stream.index) {
                    Some(old) => {
                        if self.keep_levels() {
                            stream.keep_levels(old);
                        }
                        *old = stream;
                    }
                    None => {
                        let at = state.records.partition_point(|s| s.index < stream.index);
                        state.records.insert(at, stream);
                    }
                }
            }
            ListResult::End => self.queue_emit(),
            ListResult::Error => log::debug!("audio: recording stream query failed"),
        }
    }

    fn fetch_streams(&self) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_sink_input_info_list(move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_stream(result);
            }
        });
    }

    fn fetch_stream(&self, index: u32) {
        let Some(introspect) = self.introspect() else { return };
        let me = self.me.clone();
        introspect.get_sink_input_info(index, move |result| {
            if let Some(audio) = me.upgrade() {
                audio.on_stream(result);
            }
        });
    }

    fn on_stream(&self, result: ListResult<&SinkInputInfo>) {
        match result {
            ListResult::Item(info) => {
                let mut state = self.state.borrow_mut();
                let Some(mut stream) = Stream::from_info(info) else {
                    state.streams.retain(|s| s.index != info.index);
                    return;
                };
                match state.streams.iter_mut().find(|s| s.index == stream.index) {
                    Some(old) => {
                        if self.keep_levels() {
                            stream.keep_levels(old);
                        }
                        *old = stream;
                    }
                    None => {
                        let at = state.streams.partition_point(|s| s.index < stream.index);
                        state.streams.insert(at, stream);
                    }
                }
            }
            ListResult::End => self.queue_emit(),
            ListResult::Error => log::debug!("audio: stream query failed"),
        }
    }
}

/// Loudest channel as a fraction of 100 %.
fn fraction(channels: &ChannelVolumes) -> f64 {
    channels.max().0 as f64 / Volume::NORMAL.0 as f64
}

/// `channels` scaled so the loudest is at `volume` (1.0 = 100 %).
fn scaled(mut channels: ChannelVolumes, volume: f64) -> Option<ChannelVolumes> {
    let raw = (volume.max(0.0) * Volume::NORMAL.0 as f64).round().min(Volume::MAX.0 as f64) as u32;
    channels.scale(Volume(raw)).copied()
}

/// 1, 2, 4, 8, 16, then 30 s between reconnect attempts.
fn backoff_delay(attempt: u32) -> Duration {
    Duration::from_secs((1u64 << attempt.min(5)).min(30))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(left: f64, right: f64) -> ChannelVolumes {
        let mut channels = ChannelVolumes::default();
        channels.set_len(2);
        channels.get_mut()[0] = Volume((left * Volume::NORMAL.0 as f64) as u32);
        channels.get_mut()[1] = Volume((right * Volume::NORMAL.0 as f64) as u32);
        channels
    }

    #[test]
    fn only_sink_is_unambiguous_without_a_default() {
        let device = Device::new(1, Some("speakers"), None, stereo(0.5, 0.5), false);
        let mut state = AudioState { sinks: vec![device], ..Default::default() };
        assert_eq!(state.sink().unwrap().index, 1);
        state.default_sink = Some("@DEFAULT_SINK@".into());
        assert_eq!(state.sink().unwrap().index, 1);
        state.default_sink = Some("other".into());
        assert!(state.sink().is_none());
        state.sinks.push(Device::new(2, Some("other"), None, stereo(0.4, 0.4), false));
        assert_eq!(state.sink().unwrap().index, 2);
        state.default_sink = None;
        assert!(state.sink().is_none());
    }

    #[test]
    fn volume_is_the_loudest_channel() {
        assert!((fraction(&stereo(0.5, 0.8)) - 0.8).abs() < 1e-4);
    }

    #[test]
    fn scaling_keeps_the_balance() {
        let channels = scaled(stereo(0.5, 1.0), 0.6).unwrap();
        assert!((fraction(&channels) - 0.6).abs() < 1e-4);
        let left = channels.get()[0].0 as f64 / Volume::NORMAL.0 as f64;
        assert!((left - 0.3).abs() < 1e-3, "{left}");
        // A silent device comes back on every channel.
        let channels = scaled(stereo(0.0, 0.0), 0.4).unwrap();
        assert!(channels.get().iter().all(|v| (v.0 as f64 / Volume::NORMAL.0 as f64 - 0.4).abs() < 1e-4));
    }

    #[test]
    fn backoff_grows_and_caps() {
        let secs: Vec<_> = (0..8).map(|n| backoff_delay(n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 30, 30, 30]);
    }
}
