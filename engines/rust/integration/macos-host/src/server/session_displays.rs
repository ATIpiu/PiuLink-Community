use super::*;

struct VirtualResizeRollback<'a> {
    virtuals: &'a Mutex<VirtualDisplays>,
    pending: Option<(u32, u32, u32, u32, bool)>,
}

impl<'a> VirtualResizeRollback<'a> {
    fn new(virtuals: &'a Mutex<VirtualDisplays>) -> Self {
        Self {
            virtuals,
            pending: None,
        }
    }

    fn arm(&mut self, display_id: u32, width: u32, height: u32, fps: u32, hidpi: bool) {
        self.pending = Some((display_id, width, height, fps, hidpi));
    }

    fn disarm(&mut self) {
        self.pending = None;
    }
}

impl Drop for VirtualResizeRollback<'_> {
    fn drop(&mut self) {
        if let Some((disp_id, prev_w, prev_h, prev_fps, prev_hidpi)) = self.pending.take() {
            if let Err(err) = self.virtuals.lock().unwrap().resize_in_place(
                disp_id,
                prev_w,
                prev_h,
                prev_fps,
                prev_hidpi,
            ) {
                eprintln!(
                    "Failed to roll back virtual display {disp_id} to {prev_w}x{prev_h}@{prev_fps}: {err}"
                );
            }
        }
    }
}

impl Host {
    pub(super) fn session_displays(
        &self,
        body: &[u8],
        channel: Channel,
        certificate: &[u8],
        access: MutexGuard<'_, AccessState>,
    ) -> Result<(u16, Value)> {
        let error = |status, code| (status, json!({"error": code}));
        let (id, action) = match displays::session_request(body) {
            Ok(command) => command,
            Err(rejection) => return Ok(error(rejection.status, rejection.code)),
        };
        let Some(session) = self
            .sessions
            .prepared_session_token(certificate, channel, id)
        else {
            return Ok(error(403, "session_required"));
        };
        // Release global Host::access before running display probes, virtual display subprocesses,
        // or capture transitions so live remote microphone streams are never starved.
        drop(access);
        let current = match self
            .sessions
            .display_session(certificate, channel, id, None)
        {
            Some(Ok(update)) => match update.wait() {
                Ok(current) => current,
                Err(failure) => return Ok(error(409, failure.code())),
            },
            Some(Err(failure)) => return Ok(error(409, failure.code())),
            None => return Ok(error(403, "session_required")),
        };
        if let SessionAction::Unsupported(code) = action {
            return Ok(error(409, code));
        }
        if let SessionAction::StreamMode { key, .. }
        | SessionAction::PhysicalMode { key, .. }
        | SessionAction::VirtualMode { key, .. } = action
        {
            if key != displays::output_key(&self.identity.id, current.display) {
                return Ok(error(409, "outputs_changed"));
            }
        }
        let inventory = match self.capture_inventory() {
            Ok(inventory) => inventory,
            Err(err) => {
                eprintln!("Session display inventory unavailable: {err:#}");
                return Ok(error(503, "output_unavailable"));
            }
        };
        let desktop_kind = |inventory: &Inventory, display| {
            if inventory.is_physical(display) {
                Some(DisplayKind::Physical)
            } else if inventory.contains(display)
                && self.virtual_displays.lock().unwrap().contains(display)
            {
                Some(DisplayKind::Virtual)
            } else {
                None
            }
        };
        let read_desktop =
            |display| display_modes::Inventory::read(self.sessions.capture_path(), display);
        let describe = |inventory: &Inventory, state: SessionDisplay| {
            let kind = desktop_kind(inventory, state.display)?;
            read_desktop(state.display).and_then(|modes| {
                let mode = modes.describe_for_kind(
                    hex::encode(displays::output_key(&self.identity.id, state.display)),
                    kind,
                )?;
                Some((kind, mode))
            })
        };
        let render =
            |inventory: &Inventory,
             state: SessionDisplay,
             desktop: Option<(DisplayKind, display_modes::CaptureDesktop)>| {
                let mut response = inventory.session_response(
                    &self.identity.id,
                    state.display,
                    state.width,
                    state.height,
                    state.fps,
                );
                if let Some((kind, mode)) = desktop {
                    if kind == DisplayKind::Virtual {
                        let mut settings = json!(mode);
                        settings["resizeStreamAllowed"] = json!(true);
                        response["virtualDesktop"] = settings;
                    } else {
                        response["captureDesktop"] = json!(mode);
                    }
                }
                self.add_virtual_session_fields(&mut response, inventory, state, &session);
                (200, response)
            };
        let verify_session = || -> Result<bool> {
            let _access = self.access.lock().unwrap();
            Ok(self.admitted(certificate)?
                && (channel.route != ChannelRoute::Tunnel || self.authority.route_enabled(channel))
                && self
                    .sessions
                    .prepared_session_token(certificate, channel, id)
                    .is_some_and(|current| Arc::ptr_eq(&session, &current)))
        };
        let mut used_desktop_mode = false;
        let mut resize_kind: Option<&'static str> = None;
        let mut pending_remote_scale: Option<u16> = None;
        let mut virtual_resize_rollback = VirtualResizeRollback::new(&self.virtual_displays);
        let is_av1_session = self
            .sessions
            .active_session_codec(certificate, channel, id)
            == Some(crate::video::Codec::Av1);
        let clamp_av1 = |w: u32, h: u32, f: u32| -> (u32, u32, u32) {
            if is_av1_session {
                crate::session::clamp_mode_for_av1(w, h, f)
            } else {
                (w, h, f)
            }
        };
        let (target, changing_mode, update) = match action {
            SessionAction::List => {
                let desktop = describe(&inventory, current);
                if !verify_session()? {
                    return Ok(error(403, "session_required"));
                }
                return Ok(render(&inventory, current, desktop));
            }
            SessionAction::Create { .. } | SessionAction::Disable(_) => {
                let result = self
                    .change_virtual_session_display(action, &inventory, current, &session);
                return Ok(match result {
                    Ok(after) => {
                        let desktop = describe(&after, current);
                        if !verify_session()? {
                            error(403, "session_required")
                        } else {
                            render(&after, current, desktop)
                        }
                    }
                    Err((status, code)) => error(status, code),
                });
            }
            SessionAction::ExtendVirtual => {
                let (after, virtual_id) = match self.ensure_session_virtual_display(
                    &inventory,
                    current.width,
                    current.height,
                    current.fps,
                    &session,
                ) {
                    Ok(res) => res,
                    Err((status, code)) => return Ok(error(status, code)),
                };
                let switched = match self
                    .sessions
                    .display_session(certificate, channel, id, Some(virtual_id))
                {
                    Some(Ok(update)) => match update.wait() {
                        Ok(updated) => updated,
                        Err(failure) => return Ok(error(409, failure.code())),
                    },
                    Some(Err(failure)) => return Ok(error(409, failure.code())),
                    None => return Ok(error(403, "session_required")),
                };
                if !verify_session()? {
                    return Ok(error(403, "session_required"));
                }
                let desktop = describe(&after, switched);
                return Ok(render(&after, switched, desktop));
            }
            SessionAction::EnterSuperScreen { width, height, fps } => {
                let (req_width, req_height, req_fps) = clamp_av1(
                    width.unwrap_or(current.width),
                    height.unwrap_or(current.height),
                    fps.unwrap_or(current.fps),
                );
                let (after, virtual_id) = match self.ensure_session_virtual_display(
                    &inventory,
                    req_width,
                    req_height,
                    req_fps,
                    &session,
                ) {
                    Ok(res) => res,
                    Err((status, code)) => return Ok(error(status, code)),
                };
                let switched = if current.display != virtual_id {
                    match self
                        .sessions
                        .display_session(certificate, channel, id, Some(virtual_id))
                    {
                        Some(Ok(update)) => match update.wait() {
                            Ok(updated) => updated,
                            Err(failure) => return Ok(error(409, failure.code())),
                        },
                        Some(Err(failure)) => return Ok(error(409, failure.code())),
                        None => return Ok(error(403, "session_required")),
                    }
                } else {
                    current
                };
                let desired = SessionDisplay {
                    display: virtual_id,
                    width: req_width,
                    height: req_height,
                    fps: req_fps,
                };
                let final_state = if switched != desired {
                    let desktop_change = self
                        .virtual_displays
                        .lock()
                        .unwrap()
                        .supports_resize(virtual_id)
                        .then(|| {
                            read_desktop(virtual_id).and_then(|modes| {
                                modes.select_with_fps(
                                    req_width,
                                    req_height,
                                    Some(req_fps),
                                    DisplayKind::Virtual,
                                )
                            })
                        })
                        .flatten();
                    let applied = if let Some(change) = desktop_change {
                        match self.sessions.desktop_mode(
                            certificate,
                            channel,
                            id,
                            change,
                            req_width,
                            req_height,
                            Some(req_fps),
                        ) {
                            Some(Ok(update)) => match update.wait() {
                                Ok(updated) => {
                                    self.virtual_displays.lock().unwrap().record_size(
                                        virtual_id,
                                        req_width,
                                        req_height,
                                        Some(req_fps),
                                    );
                                    Some(updated)
                                }
                                Err(_) => None,
                            },
                            Some(Err(_)) => None,
                            None => return Ok(error(403, "session_required")),
                        }
                    } else {
                        None
                    };
                    match applied {
                        Some(updated) => updated,
                        None => match self.sessions.stream_mode(certificate, channel, id, desired) {
                            Some(Ok(update)) => match update.wait() {
                                Ok(updated) => updated,
                                Err(_) => switched,
                            },
                            Some(Err(_)) => switched,
                            None => return Ok(error(403, "session_required")),
                        },
                    }
                } else {
                    switched
                };
                if !verify_session()? {
                    return Ok(error(403, "session_required"));
                }
                if let Err(err) = self.set_super_screen_isolate(true) {
                    eprintln!("Failed to persist super screen isolate preference: {err:#}");
                }
                let desktop = describe(&after, final_state);
                return Ok(render(&after, final_state, desktop));
            }
            SessionAction::CloseVirtualExtension | SessionAction::ExitSuperScreen => {
                let is_exit_super_screen = matches!(action, SessionAction::ExitSuperScreen);
                let updated = if !inventory.is_physical(current.display) {
                    if let Some(physical_id) = inventory.primary_physical_id() {
                        match self
                            .sessions
                            .display_session(certificate, channel, id, Some(physical_id))
                        {
                            Some(Ok(update)) => match update.wait() {
                                Ok(switched) => switched,
                                Err(failure) => return Ok(error(409, failure.code())),
                            },
                            Some(Err(failure)) => return Ok(error(409, failure.code())),
                            None => return Ok(error(403, "session_required")),
                        }
                    } else {
                        current
                    }
                } else {
                    current
                };
                let removable: Vec<u32> = self
                    .virtual_displays
                    .lock()
                    .unwrap()
                    .session_ids(&session)
                    .into_iter()
                    .filter(|&vid| vid != updated.display)
                    .collect();
                for vid in removable {
                    let detached = self.sessions.remove_virtual_if_unused(
                        &self.virtual_displays,
                        vid,
                        Some(&session),
                    );
                    drop(detached);
                }
                let after = self.capture_inventory().unwrap_or(inventory);
                if !verify_session()? {
                    return Ok(error(403, "session_required"));
                }
                if is_exit_super_screen {
                    if let Err(err) = self.set_super_screen_isolate(false) {
                        eprintln!("Failed to persist super screen isolate preference: {err:#}");
                    }
                }
                let desktop = describe(&after, updated);
                return Ok(render(&after, updated, desktop));
            }
            SessionAction::Capture(target) => {
                let Some(display) = inventory.capture_target(&self.identity.id, target) else {
                    return Ok(error(409, "outputs_changed"));
                };
                (
                    SessionDisplay { display, ..current },
                    false,
                    self.sessions
                        .display_session(certificate, channel, id, Some(display)),
                )
            }
            SessionAction::StreamMode {
                width, height, fps, ..
            } if inventory.contains(current.display) => {
                let (width, height, fps) = clamp_av1(width, height, fps);
                let target = SessionDisplay {
                    width,
                    height,
                    fps,
                    ..current
                };
                (
                    target,
                    true,
                    self.sessions.stream_mode(certificate, channel, id, target),
                )
            }
            SessionAction::StreamMode { .. } => {
                return Ok(error(409, "outputs_changed"));
            }
            SessionAction::PhysicalMode { width, height, fps, .. } => {
                if !inventory.contains(current.display) {
                    return Ok(error(409, "outputs_changed"));
                }
                // Never mutate the user's physical Mac monitor (e.g. 5K Studio Display) when
                // a mobile client changes stream resolution; resize only the encoded video stream.
                let (width, height, target_fps) =
                    clamp_av1(width, height, fps.unwrap_or(current.fps));
                let target = SessionDisplay {
                    width,
                    height,
                    fps: target_fps,
                    ..current
                };
                (
                    target,
                    true,
                    self.sessions.stream_mode(certificate, channel, id, target),
                )
            }
            SessionAction::VirtualMode { width, height, fps, .. } => {
                if !inventory.contains(current.display) {
                    return Ok(error(409, "outputs_changed"));
                }
                let raw_fps = fps.unwrap_or(current.fps);
                let (width, height, clamped_fps) = clamp_av1(width, height, raw_fps);
                let fps = fps.map(|_| clamped_fps).or_else(|| is_av1_session.then_some(clamped_fps));
                let target = SessionDisplay {
                    width,
                    height,
                    fps: clamped_fps,
                    ..current
                };
                let is_virtual = desktop_kind(&inventory, current.display) == Some(DisplayKind::Virtual);
                let virtual_change = (is_virtual
                    && self
                        .virtual_displays
                        .lock()
                        .unwrap()
                        .supports_resize(current.display))
                .then(|| {
                    read_desktop(current.display).and_then(|modes| {
                        modes
                            .select_with_fps(width, height, fps, DisplayKind::Virtual)
                            .filter(|change| change.matches_mode(width, height, fps))
                    })
                })
                .flatten();
                if let Some(change) = virtual_change {
                    used_desktop_mode = true;
                    resize_kind = Some("virtual-desktop-mode");
                    (
                        target,
                        true,
                        self.sessions.desktop_mode(
                            certificate,
                            channel,
                            id,
                            change,
                            width,
                            height,
                            fps,
                        ),
                    )
                } else {
                    // For unlisted custom/20:9 resolutions or >60Hz rates not yet in the
                    // Quartz catalog, attempt an in-place CGVirtualDisplay::applySettings:
                    // resize first, then update SCStreamConfiguration cleanly.
                    if is_virtual {
                        let mut virtuals = self.virtual_displays.lock().unwrap();
                        let prev_state = virtuals.display_state(current.display);
                        match virtuals.resize_in_place(
                            current.display,
                            width,
                            height,
                            target.fps,
                            false,
                        ) {
                            Ok(()) => {
                                resize_kind = Some("virtual-exact");
                                if let Some((prev, prev_hidpi)) = prev_state {
                                    if (prev.width, prev.height, prev.fps, prev_hidpi)
                                        != (width, height, target.fps, false)
                                    {
                                        virtual_resize_rollback.arm(
                                            current.display,
                                            prev.width,
                                            prev.height,
                                            prev.fps,
                                            prev_hidpi,
                                        );
                                    }
                                }
                            }
                            Err(err) => {
                                eprintln!(
                                    "Virtual display in-place resize failed for display {} ({width}x{}@{}): {err}; degrading to stream scaling",
                                    current.display, height, target.fps
                                );
                                resize_kind = Some("stream-in-place");
                            }
                        }
                    }
                    (
                        target,
                        true,
                        self.sessions.stream_mode(certificate, channel, id, target),
                    )
                }
            }
            SessionAction::AutoFitStream {
                width,
                height,
                fps,
                client_dpi_percent,
                fullscreen: _,
            } => {
                if !inventory.contains(current.display) {
                    return Ok(error(409, "outputs_changed"));
                }
                let raw_w = (width & !1).clamp(320, 8192);
                let raw_h = (height & !1).clamp(240, 8192);
                let raw_fps = fps.unwrap_or(current.fps).clamp(15, 240);
                let (aligned_w, aligned_h, target_fps) = clamp_av1(raw_w, raw_h, raw_fps);
                let override_scale = self.remote_scale_percent.load(Ordering::Acquire);
                let effective_scale = if override_scale >= 100 {
                    override_scale
                } else {
                    client_dpi_percent.unwrap_or(100)
                };
                let (logical_w, logical_h, hidpi) =
                    scaled_virtual_geometry(aligned_w, aligned_h, effective_scale);
                let target = SessionDisplay {
                    display: current.display,
                    width: aligned_w,
                    height: aligned_h,
                    fps: target_fps,
                };
                if desktop_kind(&inventory, current.display) == Some(DisplayKind::Virtual) {
                    let mut virtuals = self.virtual_displays.lock().unwrap();
                    let prev_state = virtuals.display_state(current.display);
                    match virtuals.resize_in_place(
                        current.display,
                        logical_w,
                        logical_h,
                        target_fps,
                        hidpi,
                    ) {
                        Ok(()) => {
                            resize_kind = Some("virtual-exact");
                            if let Some((prev, prev_hidpi)) = prev_state {
                                if (prev.width, prev.height, prev.fps, prev_hidpi)
                                    != (logical_w, logical_h, target_fps, hidpi)
                                {
                                    virtual_resize_rollback.arm(
                                        current.display,
                                        prev.width,
                                        prev.height,
                                        prev.fps,
                                        prev_hidpi,
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "Virtual display auto-fit resize failed for display {} ({logical_w}x{logical_h}@{target_fps} hidpi={hidpi}): {err}; degrading to stream scaling",
                                current.display
                            );
                            resize_kind = Some("stream-in-place");
                        }
                    }
                } else {
                    // Never mutate the user's physical Mac monitor; reconfigure SCStream in-place.
                    resize_kind = Some("physical-stream-in-place");
                }
                (
                    target,
                    true,
                    self.sessions
                        .reconfigure_in_place(certificate, channel, id, target),
                )
            }
            SessionAction::DisplayScale { scale_percent } => {
                if !inventory.contains(current.display) {
                    return Ok(error(409, "outputs_changed"));
                }
                if desktop_kind(&inventory, current.display) != Some(DisplayKind::Virtual) {
                    return Ok(error(409, "display_mode_unavailable"));
                }
                let (logical_w, logical_h, hidpi) =
                    scaled_virtual_geometry(current.width, current.height, scale_percent);
                {
                    let mut virtuals = self.virtual_displays.lock().unwrap();
                    let prev_state = virtuals.display_state(current.display);
                    match virtuals.resize_in_place(
                        current.display,
                        logical_w,
                        logical_h,
                        current.fps,
                        hidpi,
                    ) {
                        Ok(()) => {
                            pending_remote_scale = Some(scale_percent);
                            resize_kind = Some("virtual-scale");
                            if let Some((prev, prev_hidpi)) = prev_state {
                                if (prev.width, prev.height, prev.fps, prev_hidpi)
                                    != (logical_w, logical_h, current.fps, hidpi)
                                {
                                    virtual_resize_rollback.arm(
                                        current.display,
                                        prev.width,
                                        prev.height,
                                        prev.fps,
                                        prev_hidpi,
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "Virtual display scale failed for display {} ({logical_w}x{logical_h}@{} scale={scale_percent}% hidpi={hidpi}): {err}",
                                current.display, current.fps
                            );
                            return Ok(error(409, "display_mode_unavailable"));
                        }
                    }
                }
                (
                    current,
                    true,
                    self.sessions
                        .reconfigure_in_place(certificate, channel, id, current),
                )
            }
            SessionAction::Unsupported(code) => return Ok(error(409, code)),
        };
        let conflict = |failure: DisplaySwitchError| {
            let code = match (changing_mode, failure) {
                (true, DisplaySwitchError::InvalidMode | DisplaySwitchError::OutputUnavailable) => {
                    "display_mode_unavailable"
                }
                (true, DisplaySwitchError::Busy) => "outputs_changed",
                _ => failure.code(),
            };
            error(409, code)
        };
        let update = match update {
            Some(Ok(update)) => update,
            Some(Err(failure)) => return Ok(conflict(failure)),
            None => return Ok(error(403, "session_required")),
        };
        let mut result = update.wait();
        if used_desktop_mode && matches!(result, Err(DisplaySwitchError::DesktopMode(_))) {
            // Quartz rejected the virtual desktop mode change; fall back to stream-mode
            // so the client still receives the requested resolution & FPS cleanly.
            used_desktop_mode = false;
            resize_kind = Some("stream-in-place");
            match self.sessions.stream_mode(certificate, channel, id, target) {
                Some(Ok(fallback_update)) => result = fallback_update.wait(),
                Some(Err(failure)) => result = Err(failure),
                None => return Ok(error(403, "session_required")),
            }
        }
        if !verify_session()? {
            return Ok(error(403, "session_required"));
        }
        let confirmed = match self
            .sessions
            .display_session(certificate, channel, id, None)
        {
            Some(Ok(update)) => update.wait(),
            Some(Err(failure)) => Err(failure),
            None => return Ok(error(403, "session_required")),
        };
        match (result, confirmed) {
            (Err(failure), _) | (_, Err(failure)) => Ok(conflict(failure)),
            (_, Ok(current))
                if current.display == target.display && (!changing_mode || current == target) =>
            {
                let desktop = describe(&inventory, current);
                if !verify_session()? {
                    return Ok(error(403, "session_required"));
                }
                if used_desktop_mode
                    && !desktop.as_ref().is_some_and(|(kind, desktop)| {
                        *kind == DisplayKind::Virtual
                            && desktop.current.width == target.width
                            && desktop.current.height == target.height
                    })
                {
                    return Ok(error(409, "outputs_changed"));
                }
                if used_desktop_mode {
                    self.virtual_displays.lock().unwrap().record_size(
                        current.display,
                        target.width,
                        target.height,
                        Some(target.fps),
                    );
                }
                if let Some(scale) = pending_remote_scale {
                    self.remote_scale_percent.store(scale, Ordering::Release);
                }
                virtual_resize_rollback.disarm();
                let (status, mut response) = render(&inventory, current, desktop);
                if let Some(kind) = resize_kind {
                    response["resizeKind"] = json!(kind);
                }
                Ok((status, response))
            }
            _ => Ok(error(409, "outputs_changed")),
        }
    }

    pub(super) fn add_virtual_session_fields(
        &self,
        response: &mut Value,
        inventory: &Inventory,
        current: SessionDisplay,
        session: &Arc<AtomicBool>,
    ) {
        let mut virtuals = self.virtual_displays.lock().unwrap();
        let (count, status) = virtuals.creation_capability(inventory.is_physical(current.display));
        let super_screen_available = virtuals.unavailable_reason().is_none();
        let super_screen_active =
            !inventory.is_physical(current.display) && virtuals.contains(current.display);
        let removable = virtuals
            .session_ids(session)
            .into_iter()
            .filter(|id| *id != current.display)
            .map(|id| hex::encode(displays::output_key(&self.identity.id, id)))
            .collect::<Vec<_>>();
        response["virtualCount"] = json!(count);
        response["createStatus"] = json!(status);
        response["superScreenActive"] = json!(super_screen_active);
        response["superScreenAvailable"] = json!(super_screen_available);
        response["superScreenIsolate"] = json!(self.super_screen_isolate_enabled());
        if let Some(outputs) = response["outputs"].as_array_mut() {
            for output in outputs {
                let can_remove = output["key"]
                    .as_str()
                    .is_some_and(|key| removable.iter().any(|id| id == key));
                output["captureAllowed"] = json!(true);
                output["removeAllowed"] = json!(can_remove);
            }
        }
    }

    pub(super) fn change_virtual_session_display(
        &self,
        action: SessionAction,
        before: &Inventory,
        current: SessionDisplay,
        session: &Arc<AtomicBool>,
    ) -> std::result::Result<Inventory, (u16, &'static str)> {
        const STALE: (u16, &str) = (409, "outputs_changed");
        const PROTECTED: (u16, &str) = (409, "output_protected");
        const INACTIVE: (u16, &str) = (403, "session_required");
        if session.load(Ordering::Acquire) {
            return Err(INACTIVE);
        }
        if !before.contains(current.display) || self.sessions.display_change_in_progress() {
            return Err(STALE);
        }
        let before_virtual: Vec<_> = before.virtual_ids().collect();
        let (added, removed) = match action {
            SessionAction::Create { expected_count } => {
                let mut virtuals = self.virtual_displays.lock().unwrap();
                let (count, status) =
                    virtuals.creation_capability(before.is_physical(current.display));
                if count != Some(expected_count) || before_virtual.len() != expected_count {
                    return Err(if status == "unsupported" {
                        (409, "output_unavailable")
                    } else {
                        STALE
                    });
                }
                let id = virtuals
                    .create_session(current.width, current.height, current.fps, session.clone())
                    .map_err(|_| (409, "creation_unconfirmed"))?;
                if before.contains(id) {
                    let _ = virtuals.remove(id);
                    return Err((409, "creation_unconfirmed"));
                }
                (Some(id), None)
            }
            SessionAction::Disable(key) => {
                let id = before
                    .capture_target(&self.identity.id, displays::CaptureTarget::Output(key))
                    .ok_or(STALE)?;
                let detached = {
                    let mut access = self.access.lock().unwrap();
                    access.expire();
                    if access
                        .pending_display
                        .as_ref()
                        .is_some_and(|lease| lease.display == id)
                    {
                        return Err(PROTECTED);
                    }
                    self.sessions
                        .remove_virtual_if_unused(&self.virtual_displays, id, Some(session))
                        .map_err(|code| if code == "output_protected" { PROTECTED } else { STALE })?
                };
                drop(detached);
                (None, Some(id))
            }
            _ => unreachable!("validated virtual display action"),
        };
        let until = Instant::now() + Duration::from_millis(1500);
        while !session.load(Ordering::Acquire) && Instant::now() < until {
            if let Ok(after) = self.capture_inventory() {
                let virtual_ids: Vec<_> = after.virtual_ids().collect();
                if after.contains(current.display)
                    && added.is_none_or(|id| virtual_ids.contains(&id))
                    && removed.is_none_or(|id| !after.contains(id))
                    && before_virtual
                        .iter()
                        .all(|&id| removed == Some(id) || virtual_ids.contains(&id))
                {
                    if session.load(Ordering::Acquire) {
                        break;
                    }
                    return Ok(after);
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
        if let Some(id) = added {
            let _ = self.virtual_displays.lock().unwrap().remove(id);
        }
        Err(if session.load(Ordering::Acquire) {
            INACTIVE
        } else if added.is_some() {
            (409, "creation_unconfirmed")
        } else {
            STALE
        })
    }

    fn ensure_session_virtual_display(
        &self,
        before: &Inventory,
        width: u32,
        height: u32,
        fps: u32,
        session: &Arc<AtomicBool>,
    ) -> std::result::Result<(Inventory, u32), (u16, &'static str)> {
        if session.load(Ordering::Acquire) {
            return Err((403, "session_required"));
        }
        if let Some(existing) = before.virtual_ids().next() {
            return self
                .capture_inventory()
                .map(|inv| (inv, existing))
                .map_err(|_| (503, "output_unavailable"));
        }
        let id = {
            let mut virtuals = self.virtual_displays.lock().unwrap();
            if virtuals.unavailable_reason().is_some() {
                return Err((409, "output_unavailable"));
            }
            virtuals
                .create_session(width, height, fps, session.clone())
                .map_err(|_| (409, "creation_unconfirmed"))?
        };
        let until = Instant::now() + Duration::from_millis(1500);
        while !session.load(Ordering::Acquire) && Instant::now() < until {
            if let Ok(after) = self.capture_inventory() {
                if after.virtual_ids().any(|vid| vid == id) {
                    return Ok((after, id));
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.virtual_displays.lock().unwrap().remove(id);
        Err(if session.load(Ordering::Acquire) {
            (403, "session_required")
        } else {
            (409, "creation_unconfirmed")
        })
    }
}

/// Computes the macOS CGVirtualDisplay logical geometry and HiDPI flag for a
/// requested encoded stream size and UI scale percentage (`100` = More Space / 1:1
/// logical points, `125` / `150` = intermediate scaled HiDPI, `200` = Retina 2x).
pub(crate) fn scaled_virtual_geometry(
    stream_w: u32,
    stream_h: u32,
    scale_percent: u16,
) -> (u32, u32, bool) {
    let scale = u64::from(scale_percent.clamp(100, 250));
    let raw_w = ((u64::from(stream_w) * 100 + scale / 2) / scale) as u32;
    let raw_h = ((u64::from(stream_h) * 100 + scale / 2) / scale) as u32;
    let logical_w = (raw_w & !1).clamp(320, 7680);
    let logical_h = (raw_h & !1).clamp(240, 7680);
    let hidpi = logical_w <= 3840 && logical_h <= 3840;
    (logical_w, logical_h, hidpi)
}

#[cfg(test)]
mod scale_tests {
    use super::scaled_virtual_geometry;

    #[test]
    fn maps_stream_resolution_and_scale_to_macos_logical_hidpi_modes() {
        // 2576x1364 windowed stream: 100% More Space -> 2576x1364 @ 2x HiDPI (5152x2728 backing)
        assert_eq!(scaled_virtual_geometry(2576, 1364, 100), (2576, 1364, true));
        // 125% -> 2060x1090 @ 2x HiDPI
        assert_eq!(scaled_virtual_geometry(2576, 1364, 125), (2060, 1090, true));
        // 150% -> 1716x908 @ 2x HiDPI (even-aligned)
        assert_eq!(scaled_virtual_geometry(2576, 1364, 150), (1716, 908, true));
        // 200% -> 1288x682 @ 2x HiDPI (2576x1364 backing)
        assert_eq!(scaled_virtual_geometry(2576, 1364, 200), (1288, 682, true));

        // 4K stream: 100% -> 3840x2160 @ 2x (7680x4320), 150% -> 2560x1440 @ 2x, 200% -> 1920x1080 @ 2x
        assert_eq!(scaled_virtual_geometry(3840, 2160, 100), (3840, 2160, true));
        assert_eq!(scaled_virtual_geometry(3840, 2160, 150), (2560, 1440, true));
        assert_eq!(scaled_virtual_geometry(3840, 2160, 200), (1920, 1080, true));

        // 5K stream at 100% exceeds 3840 logical ceiling -> 1x LoDPI
        assert_eq!(scaled_virtual_geometry(5120, 2880, 100), (5120, 2880, false));
    }
}
