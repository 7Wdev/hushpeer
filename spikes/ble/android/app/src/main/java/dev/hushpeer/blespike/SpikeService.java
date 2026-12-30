package dev.hushpeer.blespike;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.IBinder;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.Log;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.HashMap;
import java.util.Map;

/**
 * Runs one command in the foreground service that hushpeer has on Android (HLD §1.2). What it says goes
 * to {@code files/out.txt} in the app's own folder and to logcat, tag {@code ble-spike}.
 */
public final class SpikeService extends Service {
    private boolean busy;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        NotificationManager n = getSystemService(NotificationManager.class);
        n.createNotificationChannel(new NotificationChannel("s2", "Bluetooth test", NotificationManager.IMPORTANCE_LOW));
        startForeground(1, new Notification.Builder(this, "s2").setContentTitle("Bluetooth test runs")
                .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth).build(),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        String text = intent == null ? null : intent.getStringExtra("do");
        if (text == null) {
            stopSelf();
        } else if (busy) {
            Log.w("ble-spike", "busy: force-stop the app before the next command");
        } else {
            busy = true;
            Conn.thread("command", () -> {
                run(text.split("\\+"));
                stopSelf();
                // The next command starts from nothing, with a new random tag.
                System.exit(0);
            });
        }
        return START_NOT_STICKY;
    }

    private void run(String[] words) {
        Conn.clock = SystemClock::elapsedRealtimeNanos;
        PowerManager.WakeLock awake = null;
        try (FileOutputStream file = new FileOutputStream(getFileStreamPath("out.txt"))) {
            Out out = new Out(line -> {
                Log.i("ble-spike", line);
                write(file, line);
            });
            try {
                Map<String, String> o = new HashMap<>();
                for (int i = 1; i < words.length; i++) {
                    String[] kv = words[i].split("=", 2);
                    if (kv.length != 2) {
                        throw new Radio.Fail("not key=value: " + words[i]);
                    }
                    o.put(kv[0], kv[1]);
                }
                if ("yes".equals(o.get("wake"))) {
                    awake = getSystemService(PowerManager.class)
                            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "ble-spike:test");
                    awake.acquire(4 * 3600 * 1000L);
                }
                DroidRadio radio = new DroidRadio(this, out, o);
                String table = new Tests(radio, out, new SecureRandom().nextInt()).command(words[0], o);
                write(file, "\n" + table + "\nDONE");
            } catch (Radio.Fail | RuntimeException e) {
                // A permission that is missing ends here too.
                out.line("stopped: " + e.getClass().getSimpleName() + " " + e.getMessage());
                write(file, "DONE");
            }
        } catch (IOException e) {
            Log.e("ble-spike", "no file to write to");
        } finally {
            if (awake != null) {
                awake.release();
            }
        }
    }

    private static synchronized void write(FileOutputStream file, String line) {
        try {
            file.write((line + "\n").getBytes(StandardCharsets.UTF_8));
        } catch (IOException e) {
            Log.e("ble-spike", "the file is full or closed");
        }
    }
}
