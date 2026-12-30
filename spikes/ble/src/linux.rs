//! Linux through BlueZ (`bluer`). BlueZ passes on that something was heard, not each
//! advertisement, so "time between two" from `watch` is only a hint here.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use bluer::{
    Adapter, AdapterEvent, Address, AddressType, Device, DiscoveryFilter, DiscoveryTransport, Session, Uuid,
    adv::{Advertisement, AdvertisementHandle},
    gatt::{
        CharacteristicReader, CharacteristicWriter,
        local::{
            Application, ApplicationHandle, Characteristic, CharacteristicControlEvent, CharacteristicNotify,
            CharacteristicNotifyMethod, CharacteristicRead, CharacteristicWrite, CharacteristicWriteMethod, Service,
            characteristic_control,
        },
    },
    l2cap::{Security, SecurityLevel, SocketAddr, Stream, StreamListener},
};
use futures_util::StreamExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::Runtime,
};

use crate::{
    engine::ms,
    out::{Out, ms1},
    radio::{Fail, INFO, Link, Mode, RX, Radio, SERVICE, Sighting, TX},
    wire::Tag,
};

fn said<E: Into<bluer::Error>>(what: &'static str) -> impl Fn(E) -> Fail {
    // The kind only: BlueZ' messages can hold an address.
    move |e| format!("{what}: {:?}", e.into().kind)
}

fn io(what: &'static str) -> impl Fn(std::io::Error) -> Fail {
    move |e| format!("{what}: {:?}", e.kind())
}

const fn id(u: u128) -> Uuid {
    Uuid::from_u128(u)
}

pub struct LinuxRadio {
    rt: Runtime,
    adapter: Adapter,
    _session: Session,
    out: Arc<Out>,
    /// Counts scans; a scan ends when its number is no longer the current one.
    scan: Arc<AtomicU32>,
    served: Mutex<Option<Served>>,
}

struct Served {
    tag: Tag,
    adv: Option<AdvertisementHandle>,
    _app: ApplicationHandle,
}

impl LinuxRadio {
    pub fn open(out: Arc<Out>) -> Result<Arc<Self>, Fail> {
        let rt = Runtime::new().map_err(io("runtime"))?;
        let (session, adapter) = rt.block_on(async {
            let s = Session::new().await.map_err(said("BlueZ"))?;
            let a = s.default_adapter().await.map_err(said("adapter"))?;
            if !a.is_powered().await.map_err(said("adapter"))? {
                return Err("Bluetooth is off: turn it on first".to_owned());
            }
            Ok((s, a))
        })?;
        Ok(Arc::new(Self { rt, adapter, _session: session, out, scan: Arc::default(), served: Mutex::new(None) }))
    }

    fn advertise(&self, tag: Tag) -> Result<AdvertisementHandle, Fail> {
        let ad = Advertisement {
            service_data: [(id(SERVICE), tag.encode().to_vec())].into(),
            discoverable: Some(false),
            ..Default::default()
        };
        self.rt.block_on(self.adapter.advertise(ad)).map_err(said("advertise"))
    }
}

impl Radio for LinuxRadio {
    fn about(&self) -> Vec<(&'static str, String)> {
        self.rt.block_on(async {
            let n = self.adapter.supported_advertising_instances().await;
            vec![
                ("radio", "Linux, BlueZ".into()),
                ("advertisements at once", n.map_or("not told".into(), |n| n.to_string())),
            ]
        })
    }

    fn serve(&self, run: u32) -> Result<Receiver<Arc<dyn Link>>, Fail> {
        let (links, out) = channel::<Arc<dyn Link>>();
        let listener = self.rt.block_on(async {
            let sa = SocketAddr::new(Address::any(), AddressType::LePublic, 0);
            let l = StreamListener::bind(sa).await.map_err(io("l2cap"))?;
            let low = Security { level: SecurityLevel::Low, key_size: 0 };
            l.as_ref().set_security(low).map_err(io("l2cap"))?;
            Ok::<_, Fail>(l)
        });
        let psm = match &listener {
            Ok(l) => l.as_ref().local_addr().ok().and_then(|a| u8::try_from(a.psm).ok()).unwrap_or(0),
            Err(e) => {
                self.out.line(&format!("no L2CAP here: {e}"));
                0
            }
        };
        let tag = Tag { run, slot: 0, psm };

        let (mut writes, w_handle) = characteristic_control();
        let (mut notifies, n_handle) = characteristic_control();
        let info = tag.encode().to_vec();
        let app = Application {
            services: vec![Service {
                uuid: id(SERVICE),
                primary: true,
                characteristics: vec![
                    Characteristic {
                        uuid: id(INFO),
                        read: Some(CharacteristicRead {
                            read: true,
                            fun: Box::new(move |_| {
                                let v = info.clone();
                                Box::pin(async move { Ok(v) })
                            }),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    Characteristic {
                        uuid: id(RX),
                        write: Some(CharacteristicWrite {
                            write_without_response: true,
                            method: CharacteristicWriteMethod::Io,
                            ..Default::default()
                        }),
                        control_handle: w_handle,
                        ..Default::default()
                    },
                    Characteristic {
                        uuid: id(TX),
                        notify: Some(CharacteristicNotify {
                            notify: true,
                            method: CharacteristicNotifyMethod::Io,
                            ..Default::default()
                        }),
                        control_handle: n_handle,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let app = self.rt.block_on(self.adapter.serve_gatt_application(app)).map_err(said("service"))?;

        // A central listens on one characteristic and writes on the other. Both halves make a link.
        let (h, gatt) = (self.rt.handle().clone(), links.clone());
        self.rt.spawn(async move {
            let mut out: HashMap<Address, CharacteristicWriter> = HashMap::new();
            let mut into: HashMap<Address, CharacteristicReader> = HashMap::new();
            loop {
                let a = tokio::select! {
                    Some(CharacteristicControlEvent::Notify(n)) = notifies.next() => {
                        let a = n.device_address();
                        out.insert(a, n);
                        a
                    }
                    Some(CharacteristicControlEvent::Write(w)) = writes.next() => {
                        let a = w.device_address();
                        if let Ok(r) = w.accept() {
                            into.insert(a, r);
                        }
                        a
                    }
                    else => return,
                };
                if out.contains_key(&a)
                    && let Some(r) = into.remove(&a)
                    && let Some(w) = out.remove(&a)
                {
                    let l = GattLink::start(&h, None, r, w, vec![("kind", "gatt, this end is the peripheral".into())]);
                    if gatt.send(l).is_err() {
                        return;
                    }
                }
            }
        });
        if let Ok(l) = listener {
            let h = self.rt.handle().clone();
            self.rt.spawn(async move {
                while let Ok((s, _)) = l.accept().await {
                    if links.send(L2capLink::start(&h, s, Vec::new(), None)).is_err() {
                        return;
                    }
                }
            });
        }
        let adv = Some(self.advertise(tag)?);
        *self.served.lock().unwrap() = Some(Served { tag, adv, _app: app });
        Ok(out)
    }

    fn set_slot(&self, slot: u16, restart: bool) -> Result<(), Fail> {
        if !restart {
            return Err("BlueZ can't change the data of a running advertisement from here, use restart=yes".into());
        }
        let mut s = self.served.lock().unwrap();
        let s = s.as_mut().ok_or("not advertising")?;
        s.tag.slot = slot;
        drop(s.adv.take());
        s.adv = Some(self.advertise(s.tag)?);
        Ok(())
    }

    fn scan(&self) -> Result<Receiver<Sighting>, Fail> {
        let (tx, rx) = channel();
        let (now, mine) = (self.scan.clone(), self.scan.fetch_add(1, Ordering::Relaxed) + 1);
        let a = self.adapter.clone();
        self.rt
            .block_on(a.set_discovery_filter(DiscoveryFilter {
                transport: DiscoveryTransport::Le,
                duplicate_data: true,
                ..Default::default()
            }))
            .map_err(said("scan"))?;
        self.rt.spawn(async move {
            let Ok(events) = a.discover_devices_with_changes().await else { return };
            let mut events = std::pin::pin!(events);
            while now.load(Ordering::Relaxed) == mine {
                let Ok(e) = tokio::time::timeout(Duration::from_millis(300), events.next()).await else { continue };
                let Some(e) = e else { return };
                if let AdapterEvent::DeviceAdded(d) = e
                    && let Ok(d) = a.device(d)
                    && let Some(s) = sighting(&d).await
                    && tx.send(s).is_err()
                {
                    return;
                }
            }
        });
        Ok(rx)
    }

    fn stop_scan(&self) {
        self.scan.fetch_add(1, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(350));
    }

    fn connect(&self, to: &Sighting, mode: Mode) -> Result<Arc<dyn Link>, Fail> {
        let h = self.rt.handle().clone();
        let start = Instant::now();
        let raw = to.address.to_be_bytes();
        let address = Address::new([raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]]);
        let kind = if to.address_kind == 0 { AddressType::LePublic } else { AddressType::LeRandom };
        if mode == Mode::L2capBare {
            let s = self.rt.block_on(l2cap(address, kind, to.tag.psm))?;
            return Ok(L2capLink::start(&h, s, steps(start, "channel open after"), None));
        }
        let d = self.adapter.device(address).map_err(said("connect"))?;
        self.rt.block_on(async {
            d.connect().await.map_err(said("connect"))?;
            let mut f = steps(start, "connected after");
            let (mut info, mut rx, mut tx) = (None, None, None);
            for s in d.services().await.map_err(said("find the service"))? {
                if s.uuid().await.ok() != Some(id(SERVICE)) {
                    continue;
                }
                for c in s.characteristics().await.map_err(said("characteristics"))? {
                    match c.uuid().await.map(|u| u.as_u128()) {
                        Ok(INFO) => info = Some(c),
                        Ok(RX) => rx = Some(c),
                        Ok(TX) => tx = Some(c),
                        _ => {}
                    }
                }
            }
            let (Some(info), Some(rx), Some(tx)) = (info, rx, tx) else {
                return Err("the service isn't there".to_owned());
            };
            f.extend(steps(start, "service found after"));
            // GATT keeps its own place for the name away from programs here.
            f.push(("peer tells its name", "BlueZ doesn't let this program ask".into()));
            if mode == Mode::L2cap {
                let raw = info.read().await.map_err(said("channel number"))?;
                let psm = Tag::decode(&raw).ok_or("the peer's tag is no tag")?.psm;
                let s = l2cap(address, kind, psm).await?;
                f.extend(steps(start, "channel open after"));
                return Ok(L2capLink::start(&h, s, f, Some(d)));
            }
            let reader = tx.notify_io().await.map_err(said("notifications"))?;
            let writer = rx.write_io().await.map_err(said("write"))?;
            f.extend(steps(start, "listening after"));
            f.push(("MTU", format!("{} B", writer.mtu() + 3)));
            Ok(GattLink::start(&h, Some(d), reader, writer, f))
        })
    }
}

fn steps(start: Instant, what: &'static str) -> Vec<(&'static str, String)> {
    vec![(what, format!("{} ms", ms1(ms(start.elapsed()))))]
}

async fn l2cap(a: Address, kind: AddressType, psm: u8) -> Result<Stream, Fail> {
    if psm == 0 {
        return Err("the peer has no L2CAP channel".into());
    }
    let to = SocketAddr::new(a, kind, psm.into());
    match tokio::time::timeout(Duration::from_secs(20), Stream::connect(to)).await {
        Ok(r) => r.map_err(io("l2cap connect")),
        Err(_) => Err("l2cap connect: nothing within 20 s".into()),
    }
}

async fn sighting(d: &Device) -> Option<Sighting> {
    let raw = d.service_data().await.ok()??.remove(&id(SERVICE))?;
    let a = d.address().0;
    Some(Sighting {
        address: u64::from_be_bytes([0, 0, a[0], a[1], a[2], a[3], a[4], a[5]]),
        address_kind: match d.address_type().await {
            Ok(AddressType::LePublic) => 0,
            Ok(AddressType::LeRandom) => 1,
            _ => 2,
        },
        tag: Tag::decode(&raw)?,
        // Without one the device is only remembered, not heard.
        rssi: d.rssi().await.ok()??,
        named: d.name().await.ok().flatten().is_some_and(|n| !n.is_empty()),
        at: Instant::now(),
    })
}

fn take(rx: &Mutex<Receiver<Vec<u8>>>, wait: Duration) -> Result<Option<Vec<u8>>, Fail> {
    match rx.lock().unwrap().recv_timeout(wait) {
        Ok(b) => Ok(Some(b)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err("closed".into()),
    }
}

struct GattLink {
    h: tokio::runtime::Handle,
    /// Set on the end that connected, which also ends it.
    device: Option<Device>,
    writer: Mutex<Option<CharacteristicWriter>>,
    piece: usize,
    rx: Mutex<Receiver<Vec<u8>>>,
    facts: Vec<(&'static str, String)>,
}

impl GattLink {
    fn start(
        h: &tokio::runtime::Handle,
        device: Option<Device>,
        reader: CharacteristicReader,
        writer: CharacteristicWriter,
        facts: Vec<(&'static str, String)>,
    ) -> Arc<dyn Link> {
        let (tx, rx) = channel();
        h.spawn(async move {
            while let Ok(b) = reader.recv().await {
                if b.is_empty() || tx.send(b).is_err() {
                    return;
                }
            }
        });
        let piece = writer.mtu().clamp(20, 512);
        Arc::new(Self { h: h.clone(), device, writer: Mutex::new(Some(writer)), piece, rx: Mutex::new(rx), facts })
    }
}

impl Link for GattLink {
    fn send(&self, piece: &[u8]) -> Result<(), Fail> {
        let w = self.writer.lock().unwrap();
        self.h.block_on(w.as_ref().ok_or("closed")?.send(piece)).map_err(io("write"))
    }

    fn recv(&self, wait: Duration) -> Result<Option<Vec<u8>>, Fail> {
        take(&self.rx, wait)
    }

    fn piece(&self) -> usize {
        self.piece
    }

    fn facts(&self) -> Vec<(&'static str, String)> {
        self.facts.clone()
    }

    fn close(&self) {
        if self.writer.lock().unwrap().take().is_some()
            && let Some(d) = &self.device
        {
            let _ = self.h.block_on(d.disconnect());
        }
    }
}

struct L2capLink {
    h: tokio::runtime::Handle,
    device: Option<Device>,
    write: Mutex<Option<bluer::l2cap::stream::OwnedWriteHalf>>,
    piece: usize,
    rx: Mutex<Receiver<Vec<u8>>>,
    facts: Vec<(&'static str, String)>,
}

impl L2capLink {
    fn start(
        h: &tokio::runtime::Handle,
        s: Stream,
        mut facts: Vec<(&'static str, String)>,
        device: Option<Device>,
    ) -> Arc<dyn Link> {
        let (out, into) = (s.as_ref().send_mtu().unwrap_or(0), s.as_ref().recv_mtu().unwrap_or(0));
        facts.push(("channel MTU", format!("{out} B out, {into} B in")));
        let (mut read, write) = s.into_split();
        let (tx, rx): (Sender<Vec<u8>>, _) = channel();
        h.spawn(async move {
            let mut b = vec![0; 4096];
            while let Ok(n) = read.read(&mut b).await {
                if n == 0 || tx.send(b[..n].to_vec()).is_err() {
                    return;
                }
            }
        });
        let piece = if out == 0 { 512 } else { usize::from(out).min(512) };
        Arc::new(Self { h: h.clone(), device, write: Mutex::new(Some(write)), piece, rx: Mutex::new(rx), facts })
    }
}

impl Link for L2capLink {
    fn send(&self, piece: &[u8]) -> Result<(), Fail> {
        let mut w = self.write.lock().unwrap();
        self.h.block_on(w.as_mut().ok_or("closed")?.write_all(piece)).map_err(io("write"))
    }

    fn recv(&self, wait: Duration) -> Result<Option<Vec<u8>>, Fail> {
        take(&self.rx, wait)
    }

    fn piece(&self) -> usize {
        self.piece
    }

    fn facts(&self) -> Vec<(&'static str, String)> {
        self.facts.clone()
    }

    fn close(&self) {
        if let Some(mut w) = self.write.lock().unwrap().take() {
            let _ = self.h.block_on(w.shutdown());
            if let Some(d) = &self.device {
                let _ = self.h.block_on(d.disconnect());
            }
        }
    }
}
