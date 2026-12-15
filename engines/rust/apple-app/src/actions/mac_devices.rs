use super::{AppleAppController, DispatchResult};
use crate::state::{DeviceEntry, RouteEntry};
use piulink_client_core::Endpoint;
use serde_json::Value;
use uuid::Uuid;

impl AppleAppController {
    pub(super) fn try_dispatch_mac_devices(
        &mut self,
        action: &str,
        payload: &Value,
    ) -> Option<DispatchResult> {
        Some(match action {
            // --- Device CRUD / Selection / Favorite / Remark / Routes ---
            "select" => {
                let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("hostId"))
                    .or_else(|| payload.get("uuid"))
                    .and_then(Value::as_str)
                else {
                    return Some(DispatchResult::err(action, "缺少设备 ID。"));
                };
                if self.state.devices.iter().any(|d| d.id == id) {
                    self.state.selected_device_id = Some(id.to_owned());
                    DispatchResult::ok(action, "已选中设备。")
                } else {
                    DispatchResult::err(action, "设备不存在。")
                }
            }
            "paste" => {
                if let Some(text) = payload
                    .get("address")
                    .or_else(|| payload.get("text"))
                    .and_then(Value::as_str)
                {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        self.state.input_address = Some(trimmed.to_owned());
                        self.state.input_revision = self.state.input_revision.wrapping_add(1);
                    }
                }
                DispatchResult::ok(action, "已粘贴地址。")
            }
            "save-found" => {
                let idx_opt = payload.get("index").and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                });
                let (name, raw_addr) = if let Some(idx) = idx_opt {
                    let Some(found) = self.state.discovered.get(idx as usize).cloned() else {
                        self.state.form_error = Some("未找到所选局域网主机。".into());
                        return Some(DispatchResult::err(action, "未找到所选局域网主机。"));
                    };
                    (found.name, found.address)
                } else {
                    let n = payload
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    let a = payload
                        .get("address")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    (n, a)
                };
                let port = payload.get("port").and_then(Value::as_str).unwrap_or("");
                let formatted = Self::format_manual_address(&raw_addr, port);
                if formatted.is_empty() {
                    self.state.form_error = Some("请输入主机地址或邀请链接。".into());
                    return Some(DispatchResult::err(action, "请输入主机地址或邀请链接。"));
                }
                let is_invite = formatted.contains("://");
                if is_invite {
                    if !Self::valid_invite_url(&formatted) {
                        self.state.form_error = Some("邀请链接格式无效。".into());
                        return Some(DispatchResult::err(action, "邀请链接格式无效。"));
                    }
                } else if Endpoint::parse(&formatted).is_err() {
                    self.state.form_error = Some("请输入有效的主机名、IPv4 或 IPv6 地址。".into());
                    return Some(DispatchResult::err(action, "地址格式无效。"));
                }
                let display = if name.is_empty() {
                    if is_invite {
                        "新主机".into()
                    } else {
                        Endpoint::parse(&formatted)
                            .map(|ep| ep.host)
                            .unwrap_or_else(|_| formatted.clone())
                    }
                } else {
                    name
                };
                let id = Uuid::new_v4().to_string();
                let device = DeviceEntry {
                    id: id.clone(),
                    name: display.clone(),
                    host_name: display,
                    remark: String::new(),
                    address: formatted.clone(),
                    favorite: false,
                    paired: false,
                    recent: true,
                    authorization_required: false,
                    invite: is_invite,
                    can_disconnect_p2p: false,
                    mac_address: None,
                    invite_link: is_invite.then_some(formatted),
                    access_marker: false,
                    preferred_route_id: None,
                    routes: Vec::new(),
                    history: Vec::new(),
                    apps: vec!["Desktop".into()],
                };
                self.state.devices.push(device);
                self.state.selected_device_id = Some(id);
                self.state.modal = None;
                self.state.menu = None;
                self.state.status = "已添加设备。".into();
                DispatchResult::ok(action, "已添加设备。")
            }
            "save-new" => {
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let raw_addr = payload
                    .get("address")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let port = payload.get("port").and_then(Value::as_str).unwrap_or("");
                let formatted = Self::format_manual_address(raw_addr, port);
                if formatted.is_empty() {
                    self.state.form_error = Some("请输入主机地址或邀请链接。".into());
                    return Some(DispatchResult::err(action, "请输入主机地址或邀请链接。"));
                }
                let is_invite = formatted.contains("://");
                if is_invite {
                    if !Self::valid_invite_url(&formatted) {
                        self.state.form_error = Some("邀请链接格式无效。".into());
                        return Some(DispatchResult::err(action, "邀请链接格式无效。"));
                    }
                } else if Endpoint::parse(&formatted).is_err() {
                    self.state.form_error = Some("请输入有效的主机名、IPv4 或 IPv6 地址。".into());
                    return Some(DispatchResult::err(action, "地址格式无效。"));
                }
                let id = Uuid::new_v4().to_string();
                let host_name = if name.is_empty() {
                    if is_invite {
                        "新主机".into()
                    } else {
                        Endpoint::parse(&formatted)
                            .map(|ep| ep.host)
                            .unwrap_or_else(|_| formatted.clone())
                    }
                } else {
                    name.to_owned()
                };
                let device = DeviceEntry {
                    id: id.clone(),
                    name: host_name.clone(),
                    host_name,
                    remark: String::new(),
                    address: formatted.clone(),
                    favorite: false,
                    paired: false,
                    recent: true,
                    authorization_required: false,
                    invite: is_invite,
                    can_disconnect_p2p: false,
                    mac_address: None,
                    invite_link: is_invite.then_some(formatted),
                    access_marker: false,
                    preferred_route_id: None,
                    routes: Vec::new(),
                    history: Vec::new(),
                    apps: vec!["Desktop".into()],
                };
                self.state.devices.push(device);
                self.state.selected_device_id = Some(id);
                self.state.modal = None;
                self.state.menu = None;
                self.state.status = "已添加设备。".into();
                DispatchResult::ok(action, "已添加设备。")
            }
            "remove" => {
                let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("uuid"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.state.selected_device_id.clone())
                else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                let removing_selected = self
                    .state
                    .selected_device_id
                    .as_deref()
                    .is_some_and(|sel| sel.eq_ignore_ascii_case(&id));
                self.state.devices.retain(|d| !d.id.eq_ignore_ascii_case(&id));
                if removing_selected {
                    self.state.selected_device_id = self.state.devices.first().map(|d| d.id.clone());
                    self.state.connecting = false;
                    self.state.awaiting_access = false;
                    self.state.pairing_in_progress = false;
                    self.state.prompt = None;
                    self.state.live_stream.active = false;
                    self.state.live_stream.available = false;
                    if self.state.modal.as_deref() == Some("live-stream") {
                        self.state.modal = None;
                    }
                }
                self.state.menu = None;
                self.state.status = "已移除设备。".into();
                DispatchResult::ok(action, "已移除设备。")
            }
            "toggle-favorite" => {
                if let Some(app_name) = payload.get("app").and_then(Value::as_str) {
                    if let Some(app) = self
                        .state
                        .apps
                        .iter_mut()
                        .find(|a| a.name.eq_ignore_ascii_case(app_name))
                    {
                        app.favorite = !app.favorite;
                        return Some(DispatchResult::ok(
                            action,
                            if app.favorite { "已收藏应用。" } else { "已取消收藏应用。" },
                        ));
                    }
                    return Some(DispatchResult::err(action, "未找到应用。"));
                }
                let Some(dev) = self.device_by_id_or_selected_mut(payload) else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                dev.favorite = !dev.favorite;
                DispatchResult::ok(action, if dev.favorite { "已收藏。" } else { "已取消收藏。" })
            }
            "save-remark" => {
                let remark = payload
                    .get("remark")
                    .or_else(|| payload.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                let Some(dev) = self.device_by_id_or_selected_mut(payload) else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                if dev.host_name.is_empty() {
                    dev.host_name = dev.name.clone();
                }
                dev.remark = remark;
                dev.name = if dev.remark.is_empty() {
                    dev.host_name.clone()
                } else {
                    dev.remark.clone()
                };
                self.state.modal = None;
                DispatchResult::ok(action, "已保存备注。")
            }
            "save-address" => {
                let addr = payload.get("address").and_then(Value::as_str).unwrap_or("").trim();
                let Ok(ep) = Endpoint::parse(addr) else {
                    self.state.form_error = Some("地址无效。".into());
                    return Some(DispatchResult::err(action, "地址无效。"));
                };
                let normalized = ep.authority(ep.port);
                let Some(dev) = self.device_by_id_or_selected_mut(payload) else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                dev.address = normalized;
                self.state.modal = None;
                DispatchResult::ok(action, "已更新主机地址。")
            }
            "route-add" => {
                let raw = payload.get("address").and_then(Value::as_str).unwrap_or("").trim();
                let raw_label = payload
                    .get("label")
                    .or_else(|| payload.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let use_p2p = payload
                    .get("useP2p")
                    .or_else(|| payload.get("tunnel"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let is_invite = raw.contains("://");
                if use_p2p && !is_invite {
                    self.state.form_error = Some("仅邀请链接线路支持跨网 P2P。".into());
                    return Some(DispatchResult::err(action, "仅邀请链接线路支持跨网 P2P。"));
                }
                let normalized = if is_invite {
                    if !Self::valid_invite_url(raw) {
                        self.state.form_error = Some("邀请链接格式无效。".into());
                        return Some(DispatchResult::err(action, "邀请链接格式无效。"));
                    }
                    raw.to_owned()
                } else {
                    let Ok(ep) = Endpoint::parse(raw) else {
                        self.state.form_error = Some("线路地址无效。".into());
                        return Some(DispatchResult::err(action, "线路地址无效。"));
                    };
                    ep.authority(ep.port)
                };
                let label = if raw_label.is_empty() {
                    "备用线路".to_owned()
                } else {
                    raw_label.to_owned()
                };
                let Some(dev) = self.selected_device_mut() else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                if dev.routes.iter().any(|r| r.address.eq_ignore_ascii_case(&normalized) && r.use_p2p == use_p2p) {
                    self.state.form_error = Some("已存在这条线路。".into());
                    return Some(DispatchResult::err(action, "已存在这条线路。"));
                }
                dev.routes.push(RouteEntry {
                    id: Uuid::new_v4().to_string(),
                    label,
                    detail: normalized.clone(),
                    address: normalized,
                    active: false,
                    invite: is_invite,
                    use_p2p,
                });
                DispatchResult::ok(action, "已添加线路。")
            }
            "route-select" => {
                let route_id = payload
                    .get("routeId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let Some(dev) = self.selected_device_mut() else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                if route_id.is_empty() {
                    dev.preferred_route_id = None;
                    for r in &mut dev.routes {
                        r.active = false;
                    }
                    return Some(DispatchResult::ok(action, "已切换为默认线路。"));
                }
                if dev.routes.iter().any(|r| r.id == route_id) {
                    dev.preferred_route_id = Some(route_id.clone());
                    for r in &mut dev.routes {
                        r.active = r.id == route_id;
                    }
                    DispatchResult::ok(action, "已切换首选线路。")
                } else {
                    DispatchResult::err(action, "线路不存在。")
                }
            }
            "rename-route" | "route-rename" => {
                let route_id = payload
                    .get("routeId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let label = payload
                    .get("label")
                    .or_else(|| payload.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if action == "rename-route" && label.is_empty() {
                    self.state.modal = Some("renaming".into());
                    return Some(DispatchResult::ok(action, "已打开重命名线路。"));
                }
                let Some(dev) = self.selected_device_mut() else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                if let Some(r) = dev.routes.iter_mut().find(|r| r.id == route_id) {
                    if !label.is_empty() {
                        r.label = label.to_owned();
                    }
                    self.state.modal = Some("routes".into());
                    DispatchResult::ok(action, "已重命名线路。")
                } else {
                    DispatchResult::err(action, "线路不存在。")
                }
            }
            "delete-route" => {
                let route_id = payload
                    .get("routeId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let Some(dev) = self.selected_device_mut() else {
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                dev.routes.retain(|r| r.id != route_id);
                if dev.preferred_route_id.as_deref() == Some(route_id) {
                    dev.preferred_route_id = None;
                }
                DispatchResult::ok(action, "已删除线路。")
            }
            "use-history" => {
                let addr_from_index = payload
                    .get("index")
                    .and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                    })
                    .and_then(|idx| self.state.history.get(idx as usize).cloned());
                if let Some(item) = addr_from_index {
                    if let Some(matching) = self
                        .state
                        .devices
                        .iter()
                        .find(|d| d.address == item.detail || d.name == item.name)
                        .map(|d| d.id.clone())
                    {
                        self.state.selected_device_id = Some(matching);
                    } else if let Some(dev) = self.selected_device_mut() {
                        dev.address = item.detail;
                    }
                } else if let Some(addr) = payload.get("address").and_then(Value::as_str) {
                    if let Some(dev) = self.selected_device_mut() {
                        dev.address = addr.to_owned();
                    }
                }
                self.state.modal = None;
                self.state.menu = None;
                DispatchResult::ok(action, "已应用历史连接线路。")
            }
            _ => return None,
        })
    }
}
