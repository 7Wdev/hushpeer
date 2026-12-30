//! Windows through WinRT. There is no L2CAP for LE here, so GATT only (HLD §7.1).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU16, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Devices::Bluetooth::{
        Advertisement::{
            BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher, BluetoothLEScanningMode,
        },
        BluetoothAdapter, BluetoothAddressType, BluetoothCacheMode, BluetoothError, BluetoothLEDevice,
        BluetoothLEPreferredConnectionParameters,
        GenericAttributeProfile::*,
    },
    Foundation::TypedEventHandler,
    Security::Cryptography::CryptographicBuffer,
    Storage::Streams::IBuffer,
    core::{Array, GUID, HSTRING},
};

use crate::{
    engine::ms,
    out::{Out, ms1},
    radio::{Fail, INFO, Link, Mode, RX, Radio, SERVICE, Sighting, TX},
    wire::Tag,
};

/// The code only: Windows' own texts and ids can hold an address.
fn said(what: &'static str) -> impl Fn(windows::core::Error) -> Fail {
    move |e| format!("{what}: error 0x{:08X}", e.code().0)
}

fn buffer(b: &[u8]) -> Result<IBuffer, Fail> {
    CryptographicBuffer::CreateFromByteArray(b).map_err(said("buffer"))
}

fn bytes(b: &IBuffer) -> Option<Vec<u8>> {
    let mut a = Array::<u8>::new();
    CryptographicBuffer::CopyToByteArray(b, &mut a).ok()?;
    Some(a.to_vec())
}

pub struct WinRadio {
    out: Arc<Out>,
    watcher: Mutex<Option<BluetoothLEAdvertisementWatcher>>,
    served: Mutex<Option<Served>>,
}

struct Served {
    provider: GattServiceProvider,
    tag: Tag,
    // Dropping them would end their events.
    _rx: GattLocalCharacteristic,
    _tx: GattLocalCharacteristic,
}

impl WinRadio {
    pub fn open(out: Arc<Out>) -> Result<Arc<Self>, Fail> {
        Ok(Arc::new(Self { out, watcher: Mutex::new(None), served: Mutex::new(None) }))
    }
}

fn parameters(tag: Tag) -> Result<GattServiceProviderAdvertisingParameters, Fail> {
    let e = said("advertising parameters");
    let p = GattServiceProviderAdvertisingParameters::new().map_err(&e)?;
    p.SetIsConnectable(true).map_err(&e)?;
    // "Discoverable" puts the PC's name into the advertisement.
    p.SetIsDiscoverable(false).map_err(&e)?;
    p.SetServiceData(&buffer(&tag.encode())?).map_err(&e)?;
    Ok(p)
}

fn local(
    service: &GattLocalService,
    id: u128,
    props: GattCharacteristicProperties,
    value: Option<&[u8]>,
) -> Result<GattLocalCharacteristic, Fail> {
    let e = said("own characteristic");
    let p = GattLocalCharacteristicParameters::new().map_err(&e)?;
    p.SetCharacteristicProperties(props).map_err(&e)?;
    p.SetReadProtectionLevel(GattProtectionLevel::Plain).map_err(&e)?;
    p.SetWriteProtectionLevel(GattProtectionLevel::Plain).map_err(&e)?;
    if let Some(v) = value {
        p.SetStaticValue(&buffer(v)?).map_err(&e)?;
    }
    let r = service.CreateCharacteristicAsync(GUID::from_u128(id), &p).and_then(|o| o.join()).map_err(&e)?;
    if r.Error().map_err(&e)? != BluetoothError::Success {
        return Err(format!("own characteristic: Bluetooth error {}", r.Error().map_err(&e)?.0));
    }
    r.Characteristic().map_err(&e)
}

impl Radio for WinRadio {
    fn about(&self) -> Vec<(&'static str, String)> {
        let a = match BluetoothAdapter::GetDefaultAsync().and_then(|o| o.join()) {
            Ok(a) => a,
            Err(_) => return vec![("radio", "no Bluetooth adapter".into())],
        };
        let yes = |r: windows::core::Result<bool>| match r {
            Ok(true) => "yes".to_owned(),
            Ok(false) => "no".to_owned(),
            Err(_) => "not told".to_owned(),
        };
        vec![
            ("Bluetooth LE", yes(a.IsLowEnergySupported())),
            ("can connect to others (central)", yes(a.IsCentralRoleSupported())),
            ("can be connected to (peripheral)", yes(a.IsPeripheralRoleSupported())),
            ("2M PHY", yes(a.IsLowEnergyUncoded2MPhySupported())),
            ("extended advertising", yes(a.IsExtendedAdvertisingSupported())),
            ("L2CAP for LE", "no, Windows has none for apps".into()),
        ]
    }

    fn serve(&self, run: u32) -> Result<Receiver<Arc<dyn Link>>, Fail> {
        let e = said("service");
        let r = GattServiceProvider::CreateAsync(GUID::from_u128(SERVICE)).and_then(|o| o.join()).map_err(&e)?;
        let code = r.Error().map_err(&e)?;
        if code != BluetoothError::Success {
            return Err(format!("service: Bluetooth error {}", code.0));
        }
        let provider = r.ServiceProvider().map_err(&e)?;
        let service = provider.Service().map_err(&e)?;
        let tag = Tag { run, slot: 0, psm: 0 };
        local(&service, INFO, GattCharacteristicProperties::Read, Some(&tag.encode()))?;
        let rx = local(&service, RX, GattCharacteristicProperties::WriteWithoutResponse, None)?;
        let tx = local(&service, TX, GattCharacteristicProperties::Notify, None)?;

        let (links, out) = channel::<Arc<dyn Link>>();
        // By the client's id, which holds its address and is never said.
        let open: Arc<Mutex<HashMap<HSTRING, Sender<Vec<u8>>>>> = Arc::default();

        let (o, t) = (open.clone(), tx.clone());
        rx.WriteRequested(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<GattWriteRequestedEventArgs>| {
                let args = args.ok()?;
                let later = args.GetDeferral()?;
                let id = args.Session()?.DeviceId()?.Id()?;
                let request = args.GetRequestAsync()?.join()?;
                if let Some(b) = bytes(&request.Value()?) {
                    let mut open = o.lock().unwrap();
                    let known = open.get(&id).is_some_and(|s| s.send(b.clone()).is_ok());
                    if !known && let Some(client) = subscriber(&t, &id) {
                        let (s, r) = channel();
                        let _ = s.send(b);
                        open.insert(id, s);
                        let _ = links.send(Arc::new(ServerLink { tx: t.clone(), client, rx: Mutex::new(r), gone: AtomicBool::new(false) }));
                    }
                }
                if request.Option()? == GattWriteOption::WriteWithResponse {
                    request.Respond()?;
                }
                later.Complete()
            },
        ))
        .map_err(&e)?;

        let o = open.clone();
        tx.SubscribedClientsChanged(&TypedEventHandler::new(
            move |c: windows::core::Ref<GattLocalCharacteristic>, _| {
                let c = c.ok()?;
                // Whoever no longer listens is gone: its link ends with its sender.
                o.lock().unwrap().retain(|id, _| subscriber(c, id).is_some());
                Ok(())
            },
        ))
        .map_err(&e)?;

        let say = self.out.clone();
        provider
            .AdvertisementStatusChanged(&TypedEventHandler::new(
                move |p: windows::core::Ref<GattServiceProvider>, _| {
                    let s = match p.ok()?.AdvertisementStatus()? {
                        GattServiceProviderAdvertisementStatus::Started => "started",
                        GattServiceProviderAdvertisementStatus::StartedWithoutAllAdvertisementData => {
                            "started, but not all of its data had room"
                        }
                        GattServiceProviderAdvertisementStatus::Stopped => "stopped",
                        GattServiceProviderAdvertisementStatus::Aborted => "aborted",
                        _ => "created",
                    };
                    say.line(&format!("advertising: {s}"));
                    Ok(())
                },
            ))
            .map_err(&e)?;
        provider.StartAdvertisingWithParameters(&parameters(tag)?).map_err(said("start advertising"))?;
        *self.served.lock().unwrap() = Some(Served { provider, tag, _rx: rx, _tx: tx });
        Ok(out)
    }

    fn set_slot(&self, slot: u16, restart: bool) -> Result<(), Fail> {
        let mut s = self.served.lock().unwrap();
        let s = s.as_mut().ok_or("not advertising")?;
        s.tag.slot = slot;
        let p = parameters(s.tag)?;
        if restart {
            s.provider.StopAdvertising().map_err(said("stop advertising"))?;
            s.provider.StartAdvertisingWithParameters(&p).map_err(said("start advertising"))
        } else {
            s.provider.UpdateAdvertisingParameters(&p).map_err(said("update advertising"))
        }
    }

    fn scan(&self) -> Result<Receiver<Sighting>, Fail> {
        self.stop_scan();
        let e = said("scan");
        let (tx, rx) = channel();
        let w = BluetoothLEAdvertisementWatcher::new().map_err(&e)?;
        w.SetScanningMode(BluetoothLEScanningMode::Active).map_err(&e)?;
        w.Received(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
                if let Some(s) = sighting(args.ok()?) {
                    let _ = tx.send(s);
                }
                Ok(())
            },
        ))
        .map_err(&e)?;
        w.Start().map_err(&e)?;
        *self.watcher.lock().unwrap() = Some(w);
        Ok(rx)
    }

    fn stop_scan(&self) {
        if let Some(w) = self.watcher.lock().unwrap().take() {
            let _ = w.Stop();
        }
    }

    fn connect(&self, to: &Sighting, mode: Mode) -> Result<Arc<dyn Link>, Fail> {
        if mode != Mode::Gatt {
            return Err("Windows has no L2CAP for LE, only mode=gatt".into());
        }
        ClientLink::open(to).map(|l| l as Arc<dyn Link>)
    }
}

/// Service data of a 128-bit service is section 0x21: the id, last byte first, then the data.
fn sighting(args: &BluetoothLEAdvertisementReceivedEventArgs) -> Option<Sighting> {
    let ad = args.Advertisement().ok()?;
    let mut tag = None;
    for s in ad.GetSectionsByType(0x21).ok()? {
        let b = bytes(&s.Data().ok()?)?;
        if b.len() > 16 && b[..16] == SERVICE.to_le_bytes() {
            tag = Tag::decode(&b[16..]);
        }
    }
    Some(Sighting {
        address: args.BluetoothAddress().ok()?,
        address_kind: match args.BluetoothAddressType() {
            Ok(BluetoothAddressType::Public) => 0,
            Ok(BluetoothAddressType::Random) => 1,
            _ => 2,
        },
        tag: tag?,
        rssi: args.RawSignalStrengthInDBm().unwrap_or(0),
        named: ad.LocalName().is_ok_and(|n| !n.is_empty()),
        at: Instant::now(),
    })
}

fn subscriber(tx: &GattLocalCharacteristic, id: &HSTRING) -> Option<GattSubscribedClient> {
    let mut all = tx.SubscribedClients().ok()?.into_iter();
    all.find(|c| c.Session().and_then(|s| s.DeviceId()).and_then(|d| d.Id()).is_ok_and(|i| i == *id))
}

fn take(rx: &Mutex<Receiver<Vec<u8>>>, wait: Duration) -> Result<Option<Vec<u8>>, Fail> {
    match rx.lock().unwrap().recv_timeout(wait) {
        Ok(b) => Ok(Some(b)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err("closed".into()),
    }
}

/// The PC is the peripheral: it gets writes and answers with notifications.
struct ServerLink {
    tx: GattLocalCharacteristic,
    client: GattSubscribedClient,
    rx: Mutex<Receiver<Vec<u8>>>,
    gone: AtomicBool,
}

impl Link for ServerLink {
    fn send(&self, piece: &[u8]) -> Result<(), Fail> {
        let e = said("notify");
        if self.gone.load(Ordering::Relaxed) {
            return Err("closed".into());
        }
        let b = buffer(piece)?;
        let r = self.tx.NotifyValueForSubscribedClientAsync(&b, &self.client).and_then(|o| o.join()).map_err(&e)?;
        match r.Status().map_err(&e)? {
            GattCommunicationStatus::Success => Ok(()),
            s => Err(format!("notify: status {}", s.0)),
        }
    }

    fn recv(&self, wait: Duration) -> Result<Option<Vec<u8>>, Fail> {
        take(&self.rx, wait)
    }

    fn piece(&self) -> usize {
        self.client.MaxNotificationSize().map_or(20, usize::from).min(512)
    }

    fn facts(&self) -> Vec<(&'static str, String)> {
        vec![("piece", format!("{} B", self.piece())), ("kind", "gatt, this end is the peripheral".into())]
    }

    fn close(&self) {
        self.gone.store(true, Ordering::Relaxed);
    }
}

/// The PC is the central: it writes and gets notifications.
struct ClientLink {
    device: BluetoothLEDevice,
    session: GattSession,
    service: GattDeviceService,
    rx: GattCharacteristic,
    tx: GattCharacteristic,
    token: i64,
    pdu: AtomicU16,
    got: Mutex<Receiver<Vec<u8>>>,
    steps: Vec<(&'static str, String)>,
    name: OnceLock<String>,
    closed: AtomicBool,
}

impl ClientLink {
    fn open(to: &Sighting) -> Result<Arc<Self>, Fail> {
        let start = Instant::now();
        let e = said("connect");
        let kind = if to.address_kind == 0 { BluetoothAddressType::Public } else { BluetoothAddressType::Random };
        let device = BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(to.address, kind)
            .and_then(|o| o.join())
            .map_err(|_| "connect: Windows no longer knows this address".to_owned())?;
        // Windows 11 only; without it the numbers are Windows' own choice.
        let asked = BluetoothLEPreferredConnectionParameters::ThroughputOptimized()
            .and_then(|p| device.RequestPreferredConnectionParameters(&p));
        let session =
            GattSession::FromDeviceIdAsync(&device.BluetoothDeviceId().map_err(&e)?).and_then(|o| o.join()).map_err(&e)?;
        session.SetMaintainConnection(true).map_err(&e)?;

        let found = device
            .GetGattServicesForUuidWithCacheModeAsync(GUID::from_u128(SERVICE), BluetoothCacheMode::Uncached)
            .and_then(|o| o.join())
            .map_err(&e)?;
        match found.Status().map_err(&e)? {
            GattCommunicationStatus::Success => {}
            s => return Err(format!("find the service: status {}", s.0)),
        }
        let service = found.Services().and_then(|s| s.GetAt(0)).map_err(|_| "the service isn't there".to_owned())?;
        let one = |id: u128| -> Result<GattCharacteristic, Fail> {
            let r = service
                .GetCharacteristicsForUuidWithCacheModeAsync(GUID::from_u128(id), BluetoothCacheMode::Uncached)
                .and_then(|o| o.join())
                .map_err(said("characteristic"))?;
            r.Characteristics().and_then(|c| c.GetAt(0)).map_err(|_| "a characteristic isn't there".to_owned())
        };
        let (rx, tx) = (one(RX)?, one(TX)?);
        let discovered = ms(start.elapsed());

        let (s, got) = channel();
        let token = tx
            .ValueChanged(&TypedEventHandler::new(
                move |_, args: windows::core::Ref<GattValueChangedEventArgs>| {
                    if let Some(b) = bytes(&args.ok()?.CharacteristicValue()?) {
                        let _ = s.send(b);
                    }
                    Ok(())
                },
            ))
            .map_err(said("notifications"))?;
        let status = tx
            .WriteClientCharacteristicConfigurationDescriptorAsync(
                GattClientCharacteristicConfigurationDescriptorValue::Notify,
            )
            .and_then(|o| o.join())
            .map_err(said("notifications"))?;
        if status != GattCommunicationStatus::Success {
            return Err(format!("notifications: status {}", status.0));
        }
        let steps = vec![
            ("service found after", format!("{} ms", ms1(discovered))),
            ("listening after", format!("{} ms", ms1(ms(start.elapsed())))),
            ("fast interval asked", if asked.is_ok() { "yes" } else { "this Windows can't" }.into()),
        ];
        let pdu = AtomicU16::new(session.MaxPduSize().unwrap_or(23));
        Ok(Arc::new(Self { device, session, service, rx, tx, token, pdu, got: Mutex::new(got), steps, name: OnceLock::new(), closed: AtomicBool::new(false) }))
    }
}

/// Whether a stranger who connects can read the peer's name (GAP, 0x2A00). Never the name.
fn peer_name(device: &BluetoothLEDevice) -> String {
    let long = |short: u128| GUID::from_u128(0x0000_0000_0000_1000_8000_0080_5F9B_34FB | short << 96);
    let read = || -> windows::core::Result<Option<usize>> {
        let s = device.GetGattServicesForUuidWithCacheModeAsync(long(0x1800), BluetoothCacheMode::Uncached)?.join()?;
        let s = s.Services()?.GetAt(0)?;
        let c = s.GetCharacteristicsForUuidWithCacheModeAsync(long(0x2A00), BluetoothCacheMode::Uncached)?.join()?;
        let r = c.Characteristics()?.GetAt(0)?.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?.join()?;
        if r.Status()? != GattCommunicationStatus::Success {
            return Ok(None);
        }
        Ok(Some(r.Value()?.Length()? as usize))
    };
    match read() {
        Ok(Some(0)) => "no, it's empty".into(),
        Ok(Some(_)) => "YES, to anybody who connects".into(),
        Ok(None) | Err(_) => "Windows doesn't let this program ask".into(),
    }
}

impl Link for ClientLink {
    fn send(&self, piece: &[u8]) -> Result<(), Fail> {
        if self.closed.load(Ordering::Relaxed) {
            return Err("closed".into());
        }
        let s = self
            .rx
            .WriteValueWithOptionAsync(&buffer(piece)?, GattWriteOption::WriteWithoutResponse)
            .and_then(|o| o.join())
            .map_err(said("write"))?;
        match s {
            GattCommunicationStatus::Success => Ok(()),
            s => Err(format!("write: status {}", s.0)),
        }
    }

    fn recv(&self, wait: Duration) -> Result<Option<Vec<u8>>, Fail> {
        let r = take(&self.got, wait);
        if self.closed.load(Ordering::Relaxed) || (r == Ok(None) && self.session.SessionStatus() == Ok(GattSessionStatus::Closed)) {
            return Err("closed".into());
        }
        r
    }

    fn piece(&self) -> usize {
        // It grows once the two ends have talked about it.
        let now = self.session.MaxPduSize().unwrap_or(23);
        self.pdu.store(now, Ordering::Relaxed);
        usize::from(now).saturating_sub(3).min(512)
    }

    fn facts(&self) -> Vec<(&'static str, String)> {
        let mut f = self.steps.clone();
        // Asked only here, after the speed tests, so that no time above has it in it.
        f.push(("peer tells its name", self.name.get_or_init(|| peer_name(&self.device)).clone()));
        f.push(("MTU", format!("{} B", self.pdu.load(Ordering::Relaxed))));
        if let Ok(p) = self.device.GetConnectionParameters()
            && let (Ok(i), Ok(l)) = (p.ConnectionInterval(), p.ConnectionLatency())
        {
            f.push(("interval", format!("{} ms, latency {l}", f64::from(i) * 1.25)));
        }
        if let Ok(p) = self.device.GetConnectionPhy() {
            let phy = |i: windows::core::Result<windows::Devices::Bluetooth::BluetoothLEConnectionPhyInfo>| match i {
                Ok(i) if i.IsUncoded2MPhy() == Ok(true) => "2M",
                Ok(i) if i.IsCodedPhy() == Ok(true) => "coded",
                Ok(_) => "1M",
                Err(_) => "?",
            };
            f.push(("PHY", format!("{} out, {} in", phy(p.TransmitInfo()), phy(p.ReceiveInfo()))));
        }
        f
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::Relaxed) {
            return;
        }
        let _ = self.tx.RemoveValueChanged(self.token);
        let _ = self.session.SetMaintainConnection(false);
        // Windows lets go of the link only once all three are closed.
        let _ = self.service.Close();
        let _ = self.session.Close();
        let _ = self.device.Close();
        thread::sleep(Duration::from_millis(50));
    }
}
