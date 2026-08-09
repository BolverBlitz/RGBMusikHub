use crate::{
    model::{ColorMode, Controller, ControllerOutput, MAX_LEDS_PER_CONTROLLER},
    render::{ControllerFrame, Rgbw},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::net::{UdpSocket, lookup_host};
use tokio::sync::{OnceCell, RwLock};
use uuid::Uuid;

pub fn encode_packet(mode: ColorMode, pixels: &[Rgbw]) -> Vec<u8> {
    let channels = if mode == ColorMode::Rgbw { 4 } else { 3 };
    let mut packet = Vec::with_capacity(2 + pixels.len() * channels);
    packet.push(if mode == ColorMode::Rgbw { 3 } else { 2 });
    packet.push(2);
    for p in pixels {
        packet.extend_from_slice(&[p.r, p.g, p.b]);
        if mode == ColorMode::Rgbw {
            packet.push(p.w);
        }
    }
    packet
}

pub fn encode_packets(mode: ColorMode, pixels: &[Rgbw]) -> Vec<Vec<u8>> {
    let direct_limit = if mode == ColorMode::Rgbw { 367 } else { 490 };
    if pixels.len() <= direct_limit {
        return vec![encode_packet(mode, pixels)];
    }
    let chunk_size = if mode == ColorMode::Rgbw { 367 } else { 489 };
    pixels
        .chunks(chunk_size)
        .enumerate()
        .map(|(chunk_index, chunk)| {
            let start = u16::try_from(chunk_index * chunk_size)
                .expect("Controller-LED-Anzahl wurde validiert");
            let channels = if mode == ColorMode::Rgbw { 4 } else { 3 };
            let mut packet = Vec::with_capacity(4 + chunk.len() * channels);
            packet.push(if mode == ColorMode::Rgbw { 5 } else { 4 });
            packet.push(2);
            packet.extend_from_slice(&start.to_be_bytes());
            for pixel in chunk {
                packet.extend_from_slice(&[pixel.r, pixel.g, pixel.b]);
                if mode == ColorMode::Rgbw {
                    packet.push(pixel.w);
                }
            }
            packet
        })
        .collect()
}

pub async fn send_frames(controllers: &[Controller], frames: Vec<ControllerFrame>) {
    let map: HashMap<Uuid, &Controller> = controllers.iter().map(|c| (c.id, c)).collect();
    let tasks = frames.into_iter().filter_map(|frame| map.get(&frame.controller_id).copied().map(|controller| async move {
        if let Err(error) = send_frame(controller, &frame).await { tracing::warn!(controller=%controller.name, %error, "WLED-Frame konnte nicht gesendet werden"); }
    }));
    futures_util::future::join_all(tasks).await;
}

async fn send_frame(controller: &Controller, frame: &ControllerFrame) -> Result<()> {
    let target = resolve_target(&controller.host, controller.udp_port).await?;
    static IPV4_SOCKET: OnceCell<UdpSocket> = OnceCell::const_new();
    static IPV6_SOCKET: OnceCell<UdpSocket> = OnceCell::const_new();
    let socket = if target.is_ipv6() {
        IPV6_SOCKET
            .get_or_try_init(|| UdpSocket::bind("[::]:0"))
            .await?
    } else {
        IPV4_SOCKET
            .get_or_try_init(|| UdpSocket::bind("0.0.0.0:0"))
            .await?
    };
    for packet in encode_packets(controller.color_mode, &frame.pixels) {
        if let Err(error) = socket.send_to(&packet, target).await {
            invalidate_target(&controller.host, controller.udp_port).await;
            return Err(error.into());
        }
    }
    Ok(())
}

type AddressCache = RwLock<HashMap<(String, u16), (SocketAddr, Instant)>>;

fn address_cache() -> &'static AddressCache {
    static CACHE: OnceLock<AddressCache> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

async fn resolve_target(host: &str, port: u16) -> Result<SocketAddr> {
    const CACHE_TTL: Duration = Duration::from_secs(600);
    let key = (host.to_string(), port);
    if let Some((address, resolved_at)) = address_cache().read().await.get(&key).copied()
        && resolved_at.elapsed() < CACHE_TTL
    {
        return Ok(address);
    }
    let mut addresses = tokio::time::timeout(Duration::from_secs(2), lookup_host((host, port)))
        .await
        .context("Zeitüberschreitung bei der Hostauflösung")?
        .context("Host konnte nicht aufgelöst werden")?;
    let address = addresses.next().context("Host besitzt keine Adresse")?;
    address_cache()
        .write()
        .await
        .insert(key, (address, Instant::now()));
    Ok(address)
}

async fn invalidate_target(host: &str, port: u16) {
    address_cache()
        .write()
        .await
        .remove(&(host.to_string(), port));
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredController {
    pub name: String,
    pub host: String,
    pub udp_port: u16,
    pub led_count: u16,
    pub color_mode: ColorMode,
    pub outputs: Vec<ControllerOutput>,
}

#[derive(Debug, Deserialize)]
struct WledInfo {
    name: String,
    #[serde(default = "default_port")]
    udpport: u16,
    leds: WledLeds,
}
#[derive(Debug, Deserialize)]
struct WledLeds {
    count: u16,
    #[serde(default)]
    rgbw: bool,
    #[serde(default)]
    lc: u8,
}

#[derive(Debug, Deserialize)]
struct WledConfig {
    hw: Option<WledHardware>,
}

#[derive(Debug, Deserialize)]
struct WledHardware {
    led: Option<WledLedHardware>,
}

#[derive(Debug, Deserialize)]
struct WledLedHardware {
    #[serde(default)]
    ins: Vec<WledBus>,
}

#[derive(Debug, Deserialize)]
struct WledBus {
    start: u16,
    len: u16,
    #[serde(default)]
    pin: Vec<u8>,
    #[serde(default)]
    rev: bool,
    #[serde(default, rename = "type")]
    led_type: u8,
}
fn default_port() -> u16 {
    21_324
}

fn base_url(host: &str) -> String {
    if host.starts_with("http://") || host.starts_with("https://") {
        host.trim_end_matches('/').to_string()
    } else {
        format!("http://{host}")
    }
}

pub async fn health(host: &str) -> Result<()> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()?
        .get(format!("{}/json/info", base_url(host)))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

pub async fn inspect(host: &str) -> Result<DiscoveredController> {
    let base_url = base_url(host);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()?;
    let (info_response, config_response) = tokio::join!(
        client.get(format!("{base_url}/json/info")).send(),
        client.get(format!("{base_url}/json/cfg")).send()
    );
    let info: WledInfo = info_response?.error_for_status()?.json().await?;
    if info.leds.count == 0 || info.leds.count > MAX_LEDS_PER_CONTROLLER {
        bail!(
            "WLED meldet {} LEDs; unterstützt werden 1–{}",
            info.leds.count,
            MAX_LEDS_PER_CONTROLLER
        );
    }
    let outputs = match config_response {
        Ok(response) => match response.error_for_status() {
            Ok(response) => match response.json::<WledConfig>().await {
                Ok(config) => outputs_from_config(config, MAX_LEDS_PER_CONTROLLER),
                Err(error) => {
                    tracing::debug!(%error, "WLED-Ausgänge konnten nicht gelesen werden");
                    vec![]
                }
            },
            Err(error) => {
                tracing::debug!(%error, "WLED /json/cfg ist nicht verfügbar");
                vec![]
            }
        },
        Err(error) => {
            tracing::debug!(%error, "WLED /json/cfg ist nicht erreichbar");
            vec![]
        }
    };
    let led_count = outputs
        .iter()
        .map(|output| output.start_index.saturating_add(output.length))
        .max()
        .unwrap_or(info.leds.count)
        .max(info.leds.count);
    Ok(DiscoveredController {
        name: info.name,
        host: host
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches('/')
            .to_string(),
        udp_port: info.udpport,
        led_count,
        color_mode: if info.leds.rgbw || info.leds.lc & 0b10 != 0 {
            ColorMode::Rgbw
        } else {
            ColorMode::Rgb
        },
        outputs,
    })
}

fn outputs_from_config(config: WledConfig, led_count: u16) -> Vec<ControllerOutput> {
    config
        .hw
        .and_then(|hw| hw.led)
        .map(|led| led.ins)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter_map(|(index, bus)| {
            let index = u8::try_from(index).ok()?;
            if bus.len == 0 || bus.start.saturating_add(bus.len) > led_count {
                return None;
            }
            Some(ControllerOutput {
                index,
                name: format!("Ausgang {}", index + 1),
                start_index: bus.start,
                length: bus.len,
                pins: bus.pin,
                reversed: bus.rev,
                led_type: bus.led_type,
            })
        })
        .collect()
}

pub async fn discover() -> Vec<DiscoveredController> {
    const SERVICE_TYPE: &str = "_http._tcp.local.";
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return vec![];
    };
    let mut hosts = std::collections::HashSet::new();

    // A second browse on the same daemon forces another immediate mDNS query. This
    // avoids requiring a second UI click when Windows' multicast cache starts cold.
    for _ in 0..2 {
        let Ok(receiver) = daemon.browse(SERVICE_TYPE) else {
            break;
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut last_resolution = None;
        while std::time::Instant::now() < deadline {
            if let Ok(mdns_sd::ServiceEvent::ServiceResolved(info)) =
                receiver.recv_timeout(std::time::Duration::from_millis(200))
            {
                let addresses = info.get_addresses_v4();
                if addresses.is_empty() {
                    hosts.insert(info.get_hostname().trim_end_matches('.').to_string());
                } else {
                    hosts.extend(addresses.into_iter().map(|address| address.to_string()));
                }
                last_resolution = Some(std::time::Instant::now());
            }
            if last_resolution
                .is_some_and(|last| last.elapsed() >= std::time::Duration::from_millis(900))
            {
                break;
            }
        }
        let _ = daemon.stop_browse(SERVICE_TYPE);
        let found = inspect_hosts(&hosts).await;
        if !found.is_empty() {
            let _ = daemon.shutdown();
            return found;
        }
    }
    let _ = daemon.shutdown();
    vec![]
}

async fn inspect_hosts(hosts: &std::collections::HashSet<String>) -> Vec<DiscoveredController> {
    futures_util::future::join_all(
        hosts
            .iter()
            .cloned()
            .map(|host| async move { inspect(&host).await.ok() }),
    )
    .await
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_rgb_packet() {
        let p = encode_packet(
            ColorMode::Rgb,
            &[
                Rgbw {
                    r: 1,
                    g: 2,
                    b: 3,
                    w: 4,
                },
                Rgbw {
                    r: 5,
                    g: 6,
                    b: 7,
                    w: 8,
                },
            ],
        );
        assert_eq!(p, vec![2, 2, 1, 2, 3, 5, 6, 7]);
    }
    #[test]
    fn exact_rgbw_packet() {
        assert_eq!(
            encode_packet(
                ColorMode::Rgbw,
                &[Rgbw {
                    r: 1,
                    g: 2,
                    b: 3,
                    w: 4
                }]
            ),
            vec![3, 2, 1, 2, 3, 4]
        );
    }
    #[test]
    fn maximum_rgbw_packet_fits_ethernet_mtu() {
        let packet = encode_packet(ColorMode::Rgbw, &vec![Rgbw::default(); 367]);
        assert_eq!(packet.len(), 1470);
    }

    #[test]
    fn large_rgb_frame_is_split_into_indexed_packets() {
        let packets = encode_packets(ColorMode::Rgb, &vec![Rgbw::default(); 600]);
        assert_eq!(packets.len(), 2);
        assert_eq!(&packets[0][..4], &[4, 2, 0, 0]);
        assert_eq!(&packets[1][..4], &[4, 2, 1, 233]);
        assert!(packets.iter().all(|packet| packet.len() <= 1472));
    }

    #[test]
    fn large_rgbw_frame_uses_dnrgbw() {
        let packets = encode_packets(ColorMode::Rgbw, &vec![Rgbw::default(); 600]);
        assert_eq!(packets.len(), 2);
        assert_eq!(&packets[0][..4], &[5, 2, 0, 0]);
        assert_eq!(&packets[1][..4], &[5, 2, 1, 111]);
        assert!(packets.iter().all(|packet| packet.len() <= 1472));
    }

    #[test]
    fn parses_multiple_gpio_outputs() {
        let config: WledConfig = serde_json::from_str(
            r#"{"hw":{"led":{"ins":[
                {"start":0,"len":30,"pin":[2],"rev":false,"type":22},
                {"start":30,"len":40,"pin":[4],"rev":true,"type":22},
                {"start":70,"len":20,"pin":[16],"rev":false,"type":22}
            ]}}}"#,
        )
        .unwrap();
        let outputs = outputs_from_config(config, 90);
        assert_eq!(outputs.len(), 3);
        assert_eq!(outputs[1].pins, vec![4]);
        assert_eq!(outputs[1].start_index, 30);
        assert_eq!(outputs[1].length, 40);
        assert!(outputs[1].reversed);
    }
}
