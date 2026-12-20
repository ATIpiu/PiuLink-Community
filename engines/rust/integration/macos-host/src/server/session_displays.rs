use super::*;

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
                && self
                    .virtual_displays
                    .lock()
                    .unwrap()
                    .session_supports_resize(display, &session)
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
                let mode = modes.describe(hex::encode(displays::output_key(
                    &self.identity.id,
                    state.display,
                )))?;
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
        let resizing_desktop = match action {
            SessionAction::PhysicalMode { .. } => Some(DisplayKind::Physical),
            SessionAction::VirtualMode { .. } => Some(DisplayKind::Virtual),
            _ => None,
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
                let target = SessionDisplay {
                    width,
                    height,
                    fps: fps.unwrap_or(current.fps),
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
                let Some(kind) = desktop_kind(&inventory, current.display)
                    .filter(|kind| Some(*kind) == resizing_desktop)
                else {
                    return Ok(error(409, "output_protected"));
                };
                let Some(modes) = read_desktop(current.display) else {
                    return Ok(error(409, "output_protected"));
                };
                let Some(change) = modes.select(width, height, kind)
                    .filter(|change| fps.is_none_or(|fps| fps == change.target_fps())) else {
                    return Ok(error(409, "display_mode_unavailable"));
                };
                let target = SessionDisplay {
                    width,
                    height,
                    ..current
                };
                (
                    target,
                    true,
                    self.sessions
                        .desktop_mode(certificate, channel, id, change, width, height),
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
        let result = update.wait();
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
                if resizing_desktop == Some(DisplayKind::Virtual)
                    && !desktop.as_ref().is_some_and(|(kind, desktop)| {
                        *kind == DisplayKind::Virtual
                            && desktop.current.width == target.width
                            && desktop.current.height == target.height
                    })
                {
                    return Ok(error(409, "outputs_changed"));
                }
                if resizing_desktop == Some(DisplayKind::Virtual) {
                    self.virtual_displays.lock().unwrap().record_session_size(
                        current.display,
                        &session,
                        target.width,
                        target.height,
                    );
                }
                Ok(render(&inventory, current, desktop))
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
        let removable = virtuals
            .session_ids(session)
            .into_iter()
            .filter(|id| *id != current.display)
            .map(|id| hex::encode(displays::output_key(&self.identity.id, id)))
            .collect::<Vec<_>>();
        response["virtualCount"] = json!(count);
        response["createStatus"] = json!(status);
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
}
