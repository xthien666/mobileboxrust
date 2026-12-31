package com.pchub.kiosk;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

public class BootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent == null || intent.getAction() == null) return;
        String act = intent.getAction();
        if (Intent.ACTION_BOOT_COMPLETED.equals(act)
            || "android.intent.action.LOCKED_BOOT_COMPLETED".equals(act)
            || "android.intent.action.QUICKBOOT_POWERON".equals(act)) {
            try {
                Intent launch = new Intent(context, MainActivity.class);
                launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP);
                context.startActivity(launch);
            } catch (Exception e) {
                android.util.Log.w("PcHubBoot", "Failed to auto-launch MainActivity on boot", e);
            }
        }
    }
}
