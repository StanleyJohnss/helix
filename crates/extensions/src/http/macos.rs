//! hyper-util reads system HTTP proxy addresses but not CFNetwork's route for
//! a specific URL. Consult the OS for a local MCP endpoint like URLSession does.
use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, TCFType},
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
    url::{CFURL, CFURLCreateWithString, CFURLRef},
};
use hyper_util::client::proxy::matcher::Matcher;
use reqwest::{ClientBuilder, Proxy, Url};

// SAFETY: CFProxySupport.h uses opaque CF references. Both Copy functions
// return owned objects and the two exported constants are borrowed strings.
#[link(name = "CFNetwork", kind = "framework")]
unsafe extern "C" {
    fn CFNetworkCopySystemProxySettings() -> CFDictionaryRef;
    fn CFNetworkCopyProxiesForURL(url: CFURLRef, settings: CFDictionaryRef) -> CFArrayRef;
    static kCFProxyTypeKey: CFStringRef;
    static kCFProxyTypeNone: CFStringRef;
}

pub fn route(builder: ClientBuilder, endpoint: &Url) -> ClientBuilder {
    let origin = endpoint.origin();
    if !matches!(
        endpoint.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    ) || [
        "ALL_PROXY",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "all_proxy",
        "http_proxy",
        "https_proxy",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
        || local_route(endpoint) != Some(true)
    {
        return builder;
    }
    // Preserve reqwest's ordinary system selection for any redirected origin.
    let system = Matcher::from_system();
    builder.proxy(Proxy::custom(move |url| {
        if url.origin() == origin {
            return None;
        }
        system
            .intercept(&url.as_str().parse().ok()?)
            .map(|p| p.uri().to_string())
    }))
}

fn local_route(endpoint: &Url) -> Option<bool> {
    let address = CFString::new(endpoint.as_str());
    // SAFETY: the create/copy functions return retained CF objects. The proxy
    // array contains dictionaries keyed by CFString. Framework constants are borrowed.
    unsafe {
        let url = CFURLCreateWithString(
            std::ptr::null(),
            address.as_concrete_TypeRef(),
            std::ptr::null(),
        );
        if url.is_null() {
            return None;
        }
        let url = CFURL::wrap_under_create_rule(url);
        let settings = CFNetworkCopySystemProxySettings();
        if settings.is_null() {
            return None;
        }
        let settings = CFDictionary::<CFString, CFType>::wrap_under_create_rule(settings);
        let routes =
            CFNetworkCopyProxiesForURL(url.as_concrete_TypeRef(), settings.as_concrete_TypeRef());
        if routes.is_null() {
            return None;
        }
        let routes = CFArray::<CFDictionary<CFString, CFType>>::wrap_under_create_rule(routes);
        let route = routes.get(0)?;
        let key = CFString::wrap_under_get_rule(kCFProxyTypeKey);
        let kind = route.find(&key)?.downcast::<CFString>()?;
        Some(kind == CFString::wrap_under_get_rule(kCFProxyTypeNone))
    }
}
