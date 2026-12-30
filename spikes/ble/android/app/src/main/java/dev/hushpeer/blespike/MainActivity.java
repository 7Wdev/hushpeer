package dev.hushpeer.blespike;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.widget.TextView;

/** Takes a command from adb and hands it to the service: only an app in front may start one. */
public final class MainActivity extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        TextView t = new TextView(this);
        t.setPadding(48, 160, 48, 48);
        t.setText("Bluetooth test of hushpeer (spike S2).\n\nIt is started from the PC, see README.md, and can be deleted at any time.");
        setContentView(t);
        go(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        go(intent);
    }

    private void go(Intent i) {
        String text = i.getStringExtra("do");
        if (text != null) {
            startForegroundService(new Intent(this, SpikeService.class).putExtra("do", text));
        }
    }
}
