use std::sync::OnceLock as FixtureOnce;

static SCENARIO: FixtureOnce<String> = FixtureOnce::new();
static REGISTERED: std::sync::atomic::AtomicPtr<DNS_SERVICE_INSTANCE> =
    std::sync::atomic::AtomicPtr::new(ptr::null_mut());

unsafe fn fixture_text(wide: PWSTR) -> String {
    let mut length = 0;
    while *wide.add(length) != 0 {
        length += 1;
    }
    String::from_utf16(std::slice::from_raw_parts(wide, length)).unwrap()
}

unsafe extern "system" fn fixture_register(
    request: *const DNS_SERVICE_REGISTER_REQUEST,
    _: *mut DNS_SERVICE_CANCEL,
) -> u32 {
    let request = &*request;
    let instance = &*request.pServiceInstance;
    println!(
        "register {} {} {} {} {} {} {} {} {} {} {}",
        fixture_text(instance.pszInstanceName),
        fixture_text(instance.pszHostName),
        instance.wPort,
        request.Version,
        request.InterfaceIndex,
        request.unicastEnabled,
        instance.dwPropertyCount,
        u8::from((*instance.keys).is_null() && (*instance.values).is_null()),
        u8::from(instance.ip4Address.is_null() && instance.ip6Address.is_null()),
        instance.wPriority,
        instance.wWeight
    );
    let scenario = SCENARIO.get().unwrap().as_str();
    if scenario == "start-error" {
        return 5;
    }
    let callback = request.pRegisterCompletionCallback.unwrap();
    if matches!(scenario, "callback-error" | "missing-instance") {
        callback(
            if scenario == "callback-error" { 5 } else { 0 },
            request.pQueryContext,
            ptr::null(),
        );
    } else {
        let owned = Box::into_raw(Box::new(DNS_SERVICE_INSTANCE::default()));
        REGISTERED.store(owned, std::sync::atomic::Ordering::Relaxed);
        callback(0, request.pQueryContext, owned);
    }
    DNS_REQUEST_PENDING as u32
}

unsafe extern "system" fn fixture_deregister(
    request: *const DNS_SERVICE_REGISTER_REQUEST,
    _: *mut DNS_SERVICE_CANCEL,
) -> u32 {
    let request = &*request;
    println!(
        "remove {} {}",
        u8::from(REGISTERED.load(std::sync::atomic::Ordering::Relaxed) == request.pServiceInstance),
        request.InterfaceIndex
    );
    let scenario = SCENARIO.get().unwrap().as_str();
    if scenario == "remove-error" {
        return 5;
    }
    let callback = request.pRegisterCompletionCallback.unwrap();
    if scenario == "remove-callback-error" {
        callback(5, request.pQueryContext, ptr::null());
    } else {
        callback(
            0,
            request.pQueryContext,
            Box::into_raw(Box::new(DNS_SERVICE_INSTANCE::default())),
        );
    }
    DNS_REQUEST_PENDING as u32
}

unsafe extern "system" fn fixture_cancel(_: *const DNS_SERVICE_CANCEL) -> u32 {
    0
}

unsafe extern "system" fn fixture_free(instance: *const DNS_SERVICE_INSTANCE) {
    drop(Box::from_raw(instance.cast_mut()));
}

pub(super) fn replay() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let encoded = &args[0][1..];
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&encoded[index..index + 2], 16).unwrap())
        .collect();
    let name = String::from_utf8(bytes).unwrap();
    let _ = SCENARIO.set(args[2].clone());
    let api = Api {
        register: fixture_register,
        deregister: fixture_deregister,
        cancel: fixture_cancel,
        free: fixture_free,
    };
    let (_stop, stopped) = mpsc::channel();
    let registration = submit(
        api,
        Input::New(Description::new(
            &name,
            &name,
            args[1].parse().unwrap(),
            None,
        )),
        0,
    )
    .and_then(|pending| wait_registration(api, pending, &stopped))
    .ok()
    .flatten();
    println!("registered {}", u8::from(registration.is_some()));
    if let Some(instance) = registration {
        println!(
            "deregistered {}",
            u8::from(remove(api, instance, 0).is_ok())
        );
    }
}
