//! Диагностическая библиотека для первого APK: проверяет то, что нельзя проверить на Маке.
//! 1) HTTPS на встроенных корневых сертификатах (без Java-помощника проверки сертификатов);
//! 2) локальный сервер на 127.0.0.1 и подключение к нему;
//! 3) перехват паник в файл. Ключи и токены сюда не попадают.
use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

fn panic_text(e: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = e.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else {
        "неизвестная паника".into()
    }
}

/// Ни одна паника не должна пройти через границу JNI: она превращается в текст.
fn guard<F: FnOnce() -> String>(f: F) -> String {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(s) => s,
        Err(e) => format!("ПАНИКА: {}", panic_text(e)),
    }
}

fn to_java(env: &mut JNIEnv, s: String) -> jstring {
    env.new_string(s).map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut())
}

fn from_java(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(|j| j.into()).unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_org_steamworkers_diag_Native_info(mut env: JNIEnv, _c: JClass) -> jstring {
    let s = guard(|| {
        format!(
            "rust {} · arch={} · pointer={} бит · endian={}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH,
            usize::BITS,
            if cfg!(target_endian = "little") { "little" } else { "big" }
        )
    });
    to_java(&mut env, s)
}

#[no_mangle]
pub extern "system" fn Java_org_steamworkers_diag_Native_installPanicHook(mut env: JNIEnv, _c: JClass, path: JString) {
    let path = from_java(&mut env, &path);
    std::panic::set_hook(Box::new(move |info| {
        let line = format!("{}\n", info);
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| f.write_all(line.as_bytes()));
    }));
}

fn tls_config() -> rustls::ClientConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("версии протоколов")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// GET по HTTPS с корнями webpki-roots. Возвращает только код ответа и размер: тело не показывается.
pub fn https_get_impl(url: &str) -> String {
    guard(|| {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(r) => r,
            Err(e) => return format!("НЕТ: runtime: {}", e),
        };
        rt.block_on(async {
            let client = match reqwest::Client::builder().tls_backend_preconfigured(tls_config()).timeout(Duration::from_secs(25)).build() {
                Ok(c) => c,
                Err(e) => return format!("НЕТ: сборка клиента: {}", e),
            };
            let t0 = Instant::now();
            match client.get(url).send().await {
                Ok(r) => {
                    let status = r.status().as_u16();
                    match r.bytes().await {
                        Ok(b) => format!("OK: HTTP {} · {} байт · {} мс", status, b.len(), t0.elapsed().as_millis()),
                        Err(e) => format!("НЕТ: чтение ответа: {}", e),
                    }
                }
                Err(e) => format!("НЕТ: запрос: {} (источник: {:?})", e, std::error::Error::source(&e).map(|x| x.to_string())),
            }
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_steamworkers_diag_Native_httpsGet(mut env: JNIEnv, _c: JClass, url: JString) -> jstring {
    let url = from_java(&mut env, &url);
    let s = https_get_impl(&url);
    to_java(&mut env, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_turns_panic_into_text() {
        assert!(guard(|| -> String { panic!("x") }).starts_with("ПАНИКА: x"));
    }

    /// Нужна сеть: проверяет, что связка ring + webpki-roots + reqwest доходит до настоящего сервера.
    #[test]
    #[ignore]
    fn real_https_with_bundled_roots() {
        let r = https_get_impl("https://openrouter.ai/api/v1/models");
        println!("{}", r);
        assert!(r.starts_with("OK: HTTP 200"), "{}", r);
    }
}

static ECHO_PORT: OnceLock<u16> = OnceLock::new();

/// Запускает один процессный локальный сервер на 127.0.0.1: на любой запрос отвечает «ok». Возвращает порт или -1.
#[no_mangle]
pub extern "system" fn Java_org_steamworkers_diag_Native_startEcho(_env: JNIEnv, _c: JClass) -> jint {
    let r = catch_unwind(AssertUnwindSafe(|| {
        if let Some(p) = ECHO_PORT.get() {
            return *p as jint;
        }
        let l = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(_) => return -1,
        };
        let port = l.local_addr().map(|a| a.port()).unwrap_or(0);
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut s = s;
                    let mut buf = [0u8; 1024];
                    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
                    let _ = s.read(&mut buf);
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                });
            }
        });
        let _ = ECHO_PORT.set(port);
        port as jint
    }));
    r.unwrap_or(-1)
}

/// Подключается из того же процесса к локальному серверу и возвращает первую строку ответа.
#[no_mangle]
pub extern "system" fn Java_org_steamworkers_diag_Native_selfConnect(mut env: JNIEnv, _c: JClass, port: jint) -> jstring {
    let s = guard(|| {
        let t0 = Instant::now();
        match TcpStream::connect_timeout(&format!("127.0.0.1:{}", port).parse().unwrap(), Duration::from_secs(3)) {
            Ok(mut st) => {
                let _ = st.set_read_timeout(Some(Duration::from_secs(3)));
                let _ = st.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
                let mut out = String::new();
                let _ = st.read_to_string(&mut out);
                format!("OK: {} · {} мс", out.lines().next().unwrap_or("(пусто)"), t0.elapsed().as_millis())
            }
            Err(e) => format!("НЕТ: подключение к 127.0.0.1:{}: {}", port, e),
        }
    });
    to_java(&mut env, s)
}

/// Проверка перехвата паники на границе JNI (вызывается кнопкой, ожидается текст «ПАНИКА: …»).
#[no_mangle]
pub extern "system" fn Java_org_steamworkers_diag_Native_testPanic(mut env: JNIEnv, _c: JClass) -> jstring {
    let s = guard(|| -> String { panic!("проверочная паника") });
    to_java(&mut env, s)
}
