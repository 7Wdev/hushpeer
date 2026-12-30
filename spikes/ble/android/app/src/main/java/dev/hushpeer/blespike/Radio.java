package dev.hushpeer.blespike;

import java.io.IOException;
import java.util.Map;
import java.util.function.Consumer;

/** What the tests need from a radio, as in {@code src/radio.rs}. */
interface Radio {
    /** What went wrong, in words that hold no address. */
    final class Fail extends IOException {
        private static final long serialVersionUID = 1;

        Fail(String what) {
            super(what);
        }
    }

    final class Sighting {
        /** The system's own object to dial, only compared by {@link #address} and never said. */
        final Object device;
        final String address;
        /** 0 public, 1 random, 2 unknown. */
        final int addressKind;
        final Wire.Tag tag;
        final int rssi;
        final boolean named;
        final long at;

        Sighting(Object device, String address, int addressKind, Wire.Tag tag, int rssi, boolean named, long at) {
            this.device = device;
            this.address = address;
            this.addressKind = addressKind;
            this.tag = tag;
            this.rssi = rssi;
            this.named = named;
            this.at = at;
        }
    }

    interface Link {
        /** Waits until the system has taken the piece. */
        void send(byte[] piece, int from, int len) throws Fail;

        /** Null when nothing came in time; throws once the link is gone. */
        byte[] recv(long ms) throws Fail;

        int piece();

        Map<String, String> facts();

        void close();
    }

    Map<String, String> about();

    void serve(int run, Consumer<Link> links) throws Fail;

    void setSlot(int slot, boolean restart) throws Fail;

    void scan(Consumer<Sighting> heard) throws Fail;

    void stopScan();

    /** {@code mode} is gatt, l2cap or l2cap-bare. */
    Link connect(Sighting to, String mode) throws Fail;
}
