package dev.hushpeer.blespike;

import android.annotation.SuppressLint;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothGatt;
import android.bluetooth.BluetoothGattCallback;
import android.bluetooth.BluetoothGattCharacteristic;
import android.bluetooth.BluetoothGattDescriptor;
import android.bluetooth.BluetoothGattServer;
import android.bluetooth.BluetoothGattServerCallback;
import android.bluetooth.BluetoothGattService;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.bluetooth.BluetoothServerSocket;
import android.bluetooth.BluetoothSocket;
import android.bluetooth.BluetoothStatusCodes;
import android.bluetooth.le.AdvertiseData;
import android.bluetooth.le.AdvertisingSet;
import android.bluetooth.le.AdvertisingSetCallback;
import android.bluetooth.le.AdvertisingSetParameters;
import android.bluetooth.le.BluetoothLeAdvertiser;
import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanCallback;
import android.bluetooth.le.ScanFilter;
import android.bluetooth.le.ScanResult;
import android.bluetooth.le.ScanSettings;
import android.content.Context;
import android.os.Build;
import android.os.ParcelUuid;
import java.io.IOException;
import java.io.OutputStream;
import java.util.ArrayDeque;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;

/** Android's Bluetooth LE. The permissions are given when the app is installed, see README. */
@SuppressLint("MissingPermission")
final class DroidRadio implements Radio {
    private static final UUID SERVICE = UUID.fromString("5083b4b0-dcaf-48d4-8763-91143f95fad9");
    private static final UUID INFO = UUID.fromString("5083b4b1-dcaf-48d4-8763-91143f95fad9");
    private static final UUID RX = UUID.fromString("5083b4b2-dcaf-48d4-8763-91143f95fad9");
    private static final UUID TX = UUID.fromString("5083b4b3-dcaf-48d4-8763-91143f95fad9");
    private static final UUID LISTEN = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");
    private static final UUID GAP = UUID.fromString("00001800-0000-1000-8000-00805f9b34fb");
    private static final UUID NAME = UUID.fromString("00002a00-0000-1000-8000-00805f9b34fb");
    private static final ParcelUuid SERVICE_ID = new ParcelUuid(SERVICE);
    private static final byte[] GONE = new byte[0];

    private final Context context;
    private final BluetoothManager manager;
    private final BluetoothAdapter adapter;
    private final Out out;
    private final int advInterval;
    private final int scanMode;

    private volatile Wire.Tag tag;
    private volatile AdvertisingSet set;
    private AdvertisingSetCallback advertising;
    private ScanCallback scanning;
    private final ArrayDeque<Long> scanStarts = new ArrayDeque<>();

    DroidRadio(Context context, Out out, Map<String, String> opts) throws Fail {
        this.context = context;
        this.out = out;
        manager = context.getSystemService(BluetoothManager.class);
        adapter = manager == null ? null : manager.getAdapter();
        if (adapter == null || !adapter.isEnabled()) {
            throw new Fail("Bluetooth is off or not there");
        }
        String adv = opts.getOrDefault("adv", "low-latency");
        advInterval = adv.equals("low-power") ? AdvertisingSetParameters.INTERVAL_HIGH
                : adv.equals("balanced") ? AdvertisingSetParameters.INTERVAL_MEDIUM
                : AdvertisingSetParameters.INTERVAL_LOW;
        String scan = opts.getOrDefault("scan", "low-latency");
        scanMode = scan.equals("low-power") ? ScanSettings.SCAN_MODE_LOW_POWER
                : scan.equals("balanced") ? ScanSettings.SCAN_MODE_BALANCED
                : ScanSettings.SCAN_MODE_LOW_LATENCY;
    }

    @Override
    public Map<String, String> about() {
        Map<String, String> m = new LinkedHashMap<>();
        m.put("Android", Build.VERSION.RELEASE + " (API " + Build.VERSION.SDK_INT + ")");
        m.put("can advertise", yes(adapter.getBluetoothLeAdvertiser() != null));
        m.put("several advertisements at once", yes(adapter.isMultipleAdvertisementSupported()));
        m.put("2M PHY", yes(adapter.isLe2MPhySupported()));
        m.put("coded PHY", yes(adapter.isLeCodedPhySupported()));
        m.put("extended advertising", yes(adapter.isLeExtendedAdvertisingSupported()));
        return m;
    }

    private static String yes(boolean b) {
        return b ? "yes" : "no";
    }

    // ---- being found

    private final class Server extends BluetoothGattServerCallback {
        final Map<String, ServerLink> links = new HashMap<>();
        final Map<String, Integer> mtus = new HashMap<>();
        final LinkedBlockingQueue<Integer> added = new LinkedBlockingQueue<>();
        Consumer<Link> to;
        volatile BluetoothGattServer server;
        BluetoothGattCharacteristic tx;

        @Override
        public void onServiceAdded(int status, BluetoothGattService service) {
            added.add(status);
        }

        @Override
        public synchronized void onConnectionStateChange(BluetoothDevice d, int status, int state) {
            if (state == BluetoothProfile.STATE_DISCONNECTED) {
                mtus.remove(d.getAddress());
                ServerLink l = links.remove(d.getAddress());
                if (l != null) {
                    l.gone();
                }
            }
        }

        @Override
        public synchronized void onMtuChanged(BluetoothDevice d, int mtu) {
            mtus.put(d.getAddress(), mtu);
            ServerLink l = links.get(d.getAddress());
            if (l != null) {
                l.mtu = mtu;
            }
        }

        @Override
        public void onCharacteristicReadRequest(BluetoothDevice d, int id, int at, BluetoothGattCharacteristic c) {
            byte[] v = c.getUuid().equals(INFO) ? tag.encode() : new byte[0];
            byte[] rest = Arrays.copyOfRange(v, Math.min(at, v.length), v.length);
            server.sendResponse(d, id, BluetoothGatt.GATT_SUCCESS, at, rest);
        }

        @Override
        public void onDescriptorWriteRequest(BluetoothDevice d, int id, BluetoothGattDescriptor c, boolean prepared,
                boolean answer, int at, byte[] v) {
            if (answer) {
                server.sendResponse(d, id, BluetoothGatt.GATT_SUCCESS, at, v);
            }
        }

        @Override
        public void onCharacteristicWriteRequest(BluetoothDevice d, int id, BluetoothGattCharacteristic c,
                boolean prepared, boolean answer, int at, byte[] v) {
            ServerLink l;
            boolean fresh;
            synchronized (this) {
                l = links.get(d.getAddress());
                fresh = l == null || l.closed;
                if (fresh) {
                    l = new ServerLink(this, d, mtus.getOrDefault(d.getAddress(), 23));
                    links.put(d.getAddress(), l);
                }
            }
            l.got.add(v);
            if (answer) {
                server.sendResponse(d, id, BluetoothGatt.GATT_SUCCESS, at, v);
            }
            if (fresh) {
                to.accept(l);
            }
        }

        @Override
        public synchronized void onNotificationSent(BluetoothDevice d, int status) {
            ServerLink l = links.get(d.getAddress());
            if (l != null) {
                l.sent.add(status);
            }
        }
    }

    @Override
    public void serve(int run, Consumer<Link> links) throws Fail {
        int psm = 0;
        try {
            BluetoothServerSocket l2cap = adapter.listenUsingInsecureL2capChannel();
            psm = l2cap.getPsm();
            Conn.thread("l2cap", () -> {
                while (true) {
                    try {
                        links.accept(new SocketLink(l2cap.accept(), null, new LinkedHashMap<>()));
                    } catch (IOException e) {
                        out.line("L2CAP: no longer listening");
                        return;
                    }
                }
            });
        } catch (IOException e) {
            out.line("no L2CAP here");
        }
        tag = new Wire.Tag(run, 0, psm);

        Server s = new Server();
        s.to = links;
        s.server = manager.openGattServer(context, s);
        if (s.server == null) {
            throw new Fail("no GATT server");
        }
        BluetoothGattService service = new BluetoothGattService(SERVICE, BluetoothGattService.SERVICE_TYPE_PRIMARY);
        service.addCharacteristic(new BluetoothGattCharacteristic(INFO,
                BluetoothGattCharacteristic.PROPERTY_READ, BluetoothGattCharacteristic.PERMISSION_READ));
        service.addCharacteristic(new BluetoothGattCharacteristic(RX,
                BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE, BluetoothGattCharacteristic.PERMISSION_WRITE));
        s.tx = new BluetoothGattCharacteristic(TX, BluetoothGattCharacteristic.PROPERTY_NOTIFY, 0);
        s.tx.addDescriptor(new BluetoothGattDescriptor(LISTEN,
                BluetoothGattDescriptor.PERMISSION_READ | BluetoothGattDescriptor.PERMISSION_WRITE));
        service.addCharacteristic(s.tx);
        s.server.addService(service);
        Integer status = poll(s.added, 5000);
        if (status == null || status != BluetoothGatt.GATT_SUCCESS) {
            throw new Fail("own service: " + (status == null ? "no answer" : "status " + status));
        }
        advertise();
    }

    private AdvertiseData data() {
        // The system adds the 3 B of flags: 29 of the 31 B are used. No name.
        return new AdvertiseData.Builder().addServiceData(SERVICE_ID, tag.encode()).build();
    }

    private void advertise() throws Fail {
        BluetoothLeAdvertiser a = adapter.getBluetoothLeAdvertiser();
        if (a == null) {
            throw new Fail("this phone can't advertise");
        }
        LinkedBlockingQueue<Integer> started = new LinkedBlockingQueue<>();
        advertising = new AdvertisingSetCallback() {
            @Override
            public void onAdvertisingSetStarted(AdvertisingSet s, int power, int status) {
                set = s;
                started.add(status);
            }

            @Override
            public void onAdvertisingEnabled(AdvertisingSet s, boolean on, int status) {
                out.line("advertising: " + (on ? "on" : "off") + ", status " + status);
            }
        };
        AdvertisingSetParameters p = new AdvertisingSetParameters.Builder()
                .setLegacyMode(true).setConnectable(true).setScannable(true)
                .setInterval(advInterval).setTxPowerLevel(AdvertisingSetParameters.TX_POWER_HIGH).build();
        a.startAdvertisingSet(p, data(), null, null, null, advertising);
        Integer status = poll(started, 5000);
        if (status == null || status != AdvertisingSetCallback.ADVERTISE_SUCCESS) {
            throw new Fail("advertise: " + (status == null ? "no answer" : "status " + status));
        }
    }

    @Override
    public void setSlot(int slot, boolean restart) throws Fail {
        tag = new Wire.Tag(tag.run, slot, tag.psm);
        if (restart) {
            adapter.getBluetoothLeAdvertiser().stopAdvertisingSet(advertising);
            advertise();
        } else {
            set.setAdvertisingData(data());
        }
    }

    // ---- finding

    @Override
    public synchronized void scan(Consumer<Sighting> heard) throws Fail {
        stopScan();
        BluetoothLeScanner s = adapter.getBluetoothLeScanner();
        if (s == null) {
            throw new Fail("this phone can't scan");
        }
        // Android silently ignores the sixth start within 30 s.
        long now = Conn.now();
        if (scanStarts.size() == 4) {
            long wait = scanStarts.remove() + 31 * Conn.SECOND - now;
            if (wait > 0) {
                out.line("waiting " + wait / Conn.SECOND + " s, since Android allows only 5 scan starts in 30 s");
                Conn.sleep(wait);
            }
        }
        scanStarts.add(Conn.now());
        // With the screen off, only a scan with a filter goes on.
        ScanFilter filter = new ScanFilter.Builder()
                .setServiceData(SERVICE_ID, new byte[Wire.Tag.LEN], new byte[Wire.Tag.LEN]).build();
        ScanSettings settings = new ScanSettings.Builder().setScanMode(scanMode)
                .setCallbackType(ScanSettings.CALLBACK_TYPE_ALL_MATCHES).setReportDelay(0).build();
        scanning = new ScanCallback() {
            @Override
            public void onScanResult(int type, ScanResult r) {
                if (r.getScanRecord() == null) {
                    return;
                }
                Wire.Tag t = Wire.Tag.decode(r.getScanRecord().getServiceData(SERVICE_ID));
                if (t != null) {
                    BluetoothDevice d = r.getDevice();
                    heard.accept(new Sighting(d, d.getAddress(), kind(d), t, r.getRssi(),
                            r.getScanRecord().getDeviceName() != null, Conn.now()));
                }
            }

            @Override
            public void onScanFailed(int code) {
                out.line("scan failed: code " + code);
            }
        };
        s.startScan(Collections.singletonList(filter), settings, scanning);
    }

    private static int kind(BluetoothDevice d) {
        if (Build.VERSION.SDK_INT >= 35) {
            int k = d.getAddressType();
            return k == BluetoothDevice.ADDRESS_TYPE_PUBLIC ? 0 : k == BluetoothDevice.ADDRESS_TYPE_RANDOM ? 1 : 2;
        }
        return 2;
    }

    @Override
    public synchronized void stopScan() {
        BluetoothLeScanner s = adapter.getBluetoothLeScanner();
        if (scanning != null && s != null) {
            s.stopScan(scanning);
        }
        scanning = null;
    }

    // ---- connecting

    @Override
    public Link connect(Sighting to, String mode) throws Fail {
        BluetoothDevice d = (BluetoothDevice) to.device;
        Map<String, String> facts = new LinkedHashMap<>();
        long start = Conn.now();
        if (mode.equals("l2cap-bare")) {
            return open(d, to.tag.psm, null, facts, start);
        }
        ClientLink c = new ClientLink(d, facts, start);
        try {
            if (mode.equals("l2cap")) {
                Wire.Tag t = Wire.Tag.decode(c.read(SERVICE, INFO));
                if (t == null) {
                    throw new Fail("the peer's tag is no tag");
                }
                return open(d, t.psm, c, facts, start);
            }
            c.listen();
            return c;
        } catch (Fail e) {
            c.close();
            throw e;
        }
    }

    private Link open(BluetoothDevice d, int psm, ClientLink gatt, Map<String, String> facts, long start) throws Fail {
        if (psm == 0) {
            throw new Fail("the peer has no L2CAP channel");
        }
        BluetoothSocket s = null;
        try {
            s = d.createInsecureL2capChannel(psm);
            s.connect();
            facts.put("channel open after", since(start));
            return new SocketLink(s, gatt, facts);
        } catch (IOException e) {
            quietly(s);
            throw new Fail("the L2CAP channel did not open");
        }
    }

    private static String since(long start) {
        return Out.ms(Conn.ms(Conn.now() - start)) + " ms";
    }

    private static void quietly(BluetoothSocket s) {
        try {
            if (s != null) {
                s.close();
            }
        } catch (IOException e) {
            // Closed already.
        }
    }

    private static <T> T poll(LinkedBlockingQueue<T> q, long ms) throws Fail {
        try {
            return q.poll(ms, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            throw new Fail("interrupted");
        }
    }

    private static byte[] take(LinkedBlockingQueue<byte[]> got, long ms) throws Fail {
        byte[] b = poll(got, ms);
        if (b == GONE) {
            got.add(GONE);
            throw new Fail("closed");
        }
        return b;
    }

    /** The phone is the peripheral: it gets writes and answers with notifications. */
    private static final class ServerLink implements Link {
        final Server server;
        final BluetoothDevice device;
        final LinkedBlockingQueue<byte[]> got = new LinkedBlockingQueue<>();
        final LinkedBlockingQueue<Integer> sent = new LinkedBlockingQueue<>();
        volatile int mtu;
        volatile boolean closed;

        ServerLink(Server server, BluetoothDevice device, int mtu) {
            this.server = server;
            this.device = device;
            this.mtu = mtu;
        }

        void gone() {
            closed = true;
            got.add(GONE);
            sent.add(-1);
        }

        @Override
        @SuppressWarnings("deprecation")
        public void send(byte[] b, int from, int len) throws Fail {
            byte[] v = Arrays.copyOfRange(b, from, from + len);
            for (int i = 0; i < 400; i++) {
                if (closed) {
                    throw new Fail("closed");
                }
                sent.clear();
                int code;
                if (Build.VERSION.SDK_INT >= 33) {
                    code = server.server.notifyCharacteristicChanged(device, server.tx, false, v);
                } else {
                    server.tx.setValue(v);
                    code = server.server.notifyCharacteristicChanged(device, server.tx, false)
                            ? BluetoothStatusCodes.SUCCESS : BluetoothStatusCodes.ERROR_GATT_WRITE_REQUEST_BUSY;
                }
                if (code == BluetoothStatusCodes.SUCCESS) {
                    Integer status = poll(sent, 10_000);
                    if (status == null || status != BluetoothGatt.GATT_SUCCESS) {
                        throw new Fail("notify: " + (status == null ? "no answer within 10 s" : "status " + status));
                    }
                    return;
                }
                if (code != BluetoothStatusCodes.ERROR_GATT_WRITE_REQUEST_BUSY) {
                    throw new Fail("notify: code " + code);
                }
                Conn.sleep(5_000_000);
            }
            throw new Fail("notify: busy for 2 s");
        }

        @Override
        public byte[] recv(long ms) throws Fail {
            return take(got, ms);
        }

        @Override
        public int piece() {
            return Math.min(512, mtu - 3);
        }

        @Override
        public Map<String, String> facts() {
            return Collections.singletonMap("gatt, this end is the peripheral, MTU", mtu + " B");
        }

        @Override
        public void close() {
            closed = true;
            got.add(GONE);
        }
    }

    /** The phone is the central. Android does one GATT step at a time, so each waits for its answer. */
    private final class ClientLink extends BluetoothGattCallback implements Link {
        private static final int STATE = 1;
        private static final int MTU = 2;
        private static final int SERVICES = 3;
        private static final int READ = 4;
        private static final int DESCRIPTOR = 5;
        private static final int WRITE = 6;
        private static final int PHY = 7;

        final BluetoothGatt gatt;
        final Map<String, String> facts;
        final long start;
        final LinkedBlockingQueue<byte[]> got = new LinkedBlockingQueue<>();
        /** {what, status, value}. */
        final LinkedBlockingQueue<int[]> answers = new LinkedBlockingQueue<>();
        volatile byte[] value;
        volatile boolean closed;
        volatile int mtu = 23;
        volatile String phy = "not told";
        BluetoothGattCharacteristic rx;
        boolean asked;

        ClientLink(BluetoothDevice d, Map<String, String> facts, long start) throws Fail {
            this.facts = facts;
            this.start = start;
            gatt = d.connectGatt(context, false, this, BluetoothDevice.TRANSPORT_LE,
                    BluetoothDevice.PHY_LE_1M_MASK | BluetoothDevice.PHY_LE_2M_MASK);
            if (gatt == null) {
                throw new Fail("connect: refused");
            }
            try {
                if (await(STATE, 30_000)[2] != BluetoothProfile.STATE_CONNECTED) {
                    throw new Fail("connect: not connected");
                }
                facts.put("connected after", since(start));
                gatt.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH);
                must(gatt.requestMtu(517), "MTU");
                mtu = await(MTU, 10_000)[2];
                must(gatt.discoverServices(), "find the service");
                await(SERVICES, 20_000);
                facts.put("service found after", since(start));
                gatt.setPreferredPhy(BluetoothDevice.PHY_LE_2M_MASK, BluetoothDevice.PHY_LE_2M_MASK,
                        BluetoothDevice.PHY_OPTION_NO_PREFERRED);
            } catch (Fail e) {
                close();
                throw e;
            }
        }

        private void must(boolean ok, String what) throws Fail {
            if (!ok) {
                throw new Fail(what + ": refused");
            }
        }

        private int[] await(int what, long ms) throws Fail {
            long end = Conn.now() + ms * 1_000_000;
            while (true) {
                int[] a = poll(answers, Math.max(0, (end - Conn.now()) / 1_000_000));
                if (a == null) {
                    throw new Fail("step " + what + ": no answer within " + ms / 1000 + " s");
                }
                if (a[0] == what || a[0] == STATE) {
                    if (a[1] != BluetoothGatt.GATT_SUCCESS || a[0] != what) {
                        throw new Fail("step " + what + ": status " + a[1] + (a[0] == what ? "" : ", the link broke"));
                    }
                    return a;
                }
            }
        }

        private BluetoothGattCharacteristic find(UUID service, UUID id) {
            BluetoothGattService s = gatt.getService(service);
            return s == null ? null : s.getCharacteristic(id);
        }

        byte[] read(UUID service, UUID id) throws Fail {
            BluetoothGattCharacteristic c = find(service, id);
            if (c == null) {
                throw new Fail("the characteristic isn't there");
            }
            must(gatt.readCharacteristic(c), "read");
            await(READ, 10_000);
            return value;
        }

        @SuppressWarnings("deprecation")
        void listen() throws Fail {
            BluetoothGattCharacteristic tx = find(SERVICE, TX);
            rx = find(SERVICE, RX);
            BluetoothGattDescriptor d = tx == null ? null : tx.getDescriptor(LISTEN);
            if (rx == null || d == null) {
                throw new Fail("the service isn't there");
            }
            must(gatt.setCharacteristicNotification(tx, true), "notifications");
            if (Build.VERSION.SDK_INT >= 33) {
                must(gatt.writeDescriptor(d, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)
                        == BluetoothStatusCodes.SUCCESS, "notifications");
            } else {
                d.setValue(BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE);
                must(gatt.writeDescriptor(d), "notifications");
            }
            await(DESCRIPTOR, 10_000);
            facts.put("listening after", since(start));
        }

        /** Whether a stranger who connects can read the peer's name. Never the name itself. */
        private String peerName() {
            try {
                if (find(GAP, NAME) == null) {
                    return "Android doesn't show it to this program";
                }
                byte[] name = read(GAP, NAME);
                return name == null || name.length == 0 ? "no, it's empty" : "YES, to anybody who connects";
            } catch (Fail e) {
                return "not readable";
            }
        }

        @Override
        public void onConnectionStateChange(BluetoothGatt g, int status, int state) {
            answers.add(new int[] {STATE, status, state});
            if (state == BluetoothProfile.STATE_DISCONNECTED) {
                closed = true;
                got.add(GONE);
            }
        }

        @Override
        public void onMtuChanged(BluetoothGatt g, int mtu, int status) {
            answers.add(new int[] {MTU, status, mtu});
        }

        @Override
        public void onServicesDiscovered(BluetoothGatt g, int status) {
            answers.add(new int[] {SERVICES, status, 0});
        }

        @Override
        public void onDescriptorWrite(BluetoothGatt g, BluetoothGattDescriptor d, int status) {
            answers.add(new int[] {DESCRIPTOR, status, 0});
        }

        @Override
        public void onCharacteristicWrite(BluetoothGatt g, BluetoothGattCharacteristic c, int status) {
            answers.add(new int[] {WRITE, status, 0});
        }

        @Override
        public void onPhyUpdate(BluetoothGatt g, int tx, int rx, int status) {
            phy(tx, rx, status);
        }

        @Override
        public void onPhyRead(BluetoothGatt g, int tx, int rx, int status) {
            phy(tx, rx, status);
            answers.add(new int[] {PHY, status, 0});
        }

        private void phy(int tx, int rx, int status) {
            String[] n = {"?", "1M", "2M", "coded"};
            if (status == BluetoothGatt.GATT_SUCCESS) {
                phy = n[tx & 3] + " out, " + n[rx & 3] + " in";
            }
        }

        // API 33 and later call this one, …
        @Override
        public void onCharacteristicRead(BluetoothGatt g, BluetoothGattCharacteristic c, byte[] v, int status) {
            value = v;
            answers.add(new int[] {READ, status, 0});
        }

        @Override
        public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c, byte[] v) {
            got.add(v);
        }

        // … older ones these.
        @Override
        @SuppressWarnings("deprecation")
        public void onCharacteristicRead(BluetoothGatt g, BluetoothGattCharacteristic c, int status) {
            if (Build.VERSION.SDK_INT < 33) {
                onCharacteristicRead(g, c, c.getValue(), status);
            }
        }

        @Override
        @SuppressWarnings("deprecation")
        public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c) {
            if (Build.VERSION.SDK_INT < 33) {
                got.add(c.getValue());
            }
        }

        @Override
        @SuppressWarnings("deprecation")
        public void send(byte[] b, int from, int len) throws Fail {
            byte[] v = Arrays.copyOfRange(b, from, from + len);
            for (int i = 0; i < 400; i++) {
                if (closed) {
                    throw new Fail("closed");
                }
                int code;
                if (Build.VERSION.SDK_INT >= 33) {
                    code = gatt.writeCharacteristic(rx, v, BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE);
                } else {
                    rx.setWriteType(BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE);
                    rx.setValue(v);
                    code = gatt.writeCharacteristic(rx)
                            ? BluetoothStatusCodes.SUCCESS : BluetoothStatusCodes.ERROR_GATT_WRITE_REQUEST_BUSY;
                }
                if (code == BluetoothStatusCodes.SUCCESS) {
                    await(WRITE, 10_000);
                    return;
                }
                if (code != BluetoothStatusCodes.ERROR_GATT_WRITE_REQUEST_BUSY) {
                    throw new Fail("write: code " + code);
                }
                Conn.sleep(5_000_000);
            }
            throw new Fail("write: busy for 2 s");
        }

        @Override
        public byte[] recv(long ms) throws Fail {
            return take(got, ms);
        }

        @Override
        public int piece() {
            return Math.min(512, mtu - 3);
        }

        @Override
        public Map<String, String> facts() {
            // Asked only here, after the speed tests, so that no time above has it in it.
            if (!asked && !closed) {
                asked = true;
                try {
                    gatt.readPhy();
                    await(PHY, 5_000);
                } catch (Fail e) {
                    // It stays "not told".
                }
                facts.put("peer tells its name", peerName());
            }
            facts.put("MTU", mtu + " B");
            facts.put("PHY", phy);
            return facts;
        }

        @Override
        public void close() {
            if (!closed) {
                gatt.disconnect();
                for (int i = 0; i < 100 && !closed; i++) {
                    Conn.sleep(20_000_000);
                }
            }
            closed = true;
            got.add(GONE);
            gatt.close();
        }
    }

    /** An L2CAP channel, at either end. {@code gatt} is the connection beside it, if there is one. */
    private static final class SocketLink implements Link {
        private final BluetoothSocket socket;
        private final OutputStream stream;
        private final ClientLink gatt;
        private final Map<String, String> facts;
        private final LinkedBlockingQueue<byte[]> got = new LinkedBlockingQueue<>();

        SocketLink(BluetoothSocket s, ClientLink gatt, Map<String, String> facts) throws IOException {
            socket = s;
            stream = s.getOutputStream();
            this.gatt = gatt;
            this.facts = facts;
            facts.put("channel packet", s.getMaxTransmitPacketSize() + " B out, " + s.getMaxReceivePacketSize() + " B in");
            Conn.thread("channel", () -> {
                byte[] b = new byte[4096];
                try {
                    for (int n; (n = s.getInputStream().read(b)) > 0; ) {
                        got.add(Arrays.copyOf(b, n));
                    }
                } catch (IOException e) {
                    // The other end or this one closed it.
                }
                got.add(GONE);
            });
        }

        @Override
        public void send(byte[] b, int from, int len) throws Fail {
            try {
                stream.write(b, from, len);
            } catch (IOException e) {
                throw new Fail("closed");
            }
        }

        @Override
        public byte[] recv(long ms) throws Fail {
            return take(got, ms);
        }

        @Override
        public int piece() {
            return 512;
        }

        @Override
        public Map<String, String> facts() {
            return gatt == null ? facts : gatt.facts();
        }

        @Override
        public void close() {
            quietly(socket);
            if (gatt != null) {
                gatt.close();
            }
        }
    }
}
