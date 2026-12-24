package dev.foredge.app;

import android.Manifest;
import android.app.NativeActivity;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.ref.WeakReference;
import java.util.ArrayList;

public class MainActivity extends NativeActivity {
    private static WeakReference<MainActivity> now = new WeakReference<>(null);

    @Override protected void onCreate(Bundle state) {
        PlayerService.app = getApplicationContext();
        Native.start(this);
        now = new WeakReference<>(this);
        super.onCreate(state);
        // A recreated screen is handed its first intent again; a sign-in only counts once.
        if (state == null) signIn(getIntent());
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)
            requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 1);
    }
    @Override protected void onNewIntent(Intent i) { super.onNewIntent(i); signIn(i); }
    private static void signIn(Intent i) {
        Uri u = i == null ? null : i.getData();
        if (u != null && "audiobookshelf".equals(u.getScheme())) Native.opened(u.toString());
    }

    private static final String INSTALL = "dev.foredge.app.INSTALL";
    private static BroadcastReceiver answers;
    /** Gives an update to Android's installer. Android checks the signature and asks the person. */
    static void install(String path) {
        MainActivity a = now.get();
        if (a == null) return;
        Context app = a.getApplicationContext();
        new Thread(() -> {
            PackageInstaller pi = app.getPackageManager().getPackageInstaller();
            try {
                PackageInstaller.SessionParams p = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
                p.setAppPackageName(app.getPackageName());
                File f = new File(path);
                p.setSize(f.length());
                int id = pi.createSession(p);
                try (PackageInstaller.Session s = pi.openSession(id)) {
                    try (InputStream in = new FileInputStream(f); OutputStream out = s.openWrite("app", 0, f.length())) {
                        byte[] b = new byte[1 << 16];
                        for (int n; (n = in.read(b)) > 0; ) out.write(b, 0, n);
                        s.fsync(out);
                    }
                    listen(app);
                    // Android fills in the answer, so this one has to be changeable; it can only reach this app.
                    int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
                    s.commit(PendingIntent.getBroadcast(app, id, new Intent(INSTALL).setPackage(app.getPackageName()), flags).getIntentSender());
                }
            } catch (Exception e) { Native.installFailed(String.valueOf(e.getMessage())); }
        }, "install").start();
    }
    private static synchronized void listen(Context app) {
        if (answers != null) return;
        answers = new BroadcastReceiver() {
            @Override public void onReceive(Context c, Intent i) {
                int st = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
                if (st == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                    Intent ask = i.getParcelableExtra(Intent.EXTRA_INTENT);
                    MainActivity a = now.get();
                    try { if (a != null) a.startActivity(ask); else app.startActivity(ask.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)); } catch (Exception e) { Native.installFailed(String.valueOf(e.getMessage())); }
                } else if (st == PackageInstaller.STATUS_FAILURE_ABORTED) Native.installFailed("");
                else if (st != PackageInstaller.STATUS_SUCCESS) Native.installFailed(String.valueOf(i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)));
            }
        };
        IntentFilter f = new IntentFilter(INSTALL);
        if (Build.VERSION.SDK_INT >= 33) app.registerReceiver(answers, f, Context.RECEIVER_NOT_EXPORTED); else app.registerReceiver(answers, f);
    }

    static void leave() {
        MainActivity a = now.get();
        if (a != null) a.runOnUiThread(a::finish);
    }

    static void openUrl(String url) {
        MainActivity a = now.get();
        if (a != null) a.runOnUiThread(() -> { try { a.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE)); } catch (Exception e) { } });
    }
    static void pick(String type, boolean many) {
        MainActivity a = now.get();
        if (a == null) return;
        Intent i = new Intent(Intent.ACTION_GET_CONTENT).setType(type).addCategory(Intent.CATEGORY_OPENABLE).putExtra(Intent.EXTRA_ALLOW_MULTIPLE, many);
        a.runOnUiThread(() -> { try { a.startActivityForResult(i, 7); } catch (Exception e) { } });
    }
    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != 7 || result != RESULT_OK || data == null) return;
        ArrayList<Uri> uris = new ArrayList<>();
        ClipData c = data.getClipData();
        if (c != null) for (int n = 0; n < c.getItemCount(); n++) uris.add(c.getItemAt(n).getUri());
        else if (data.getData() != null) uris.add(data.getData());
        // Copying a large book takes a while, so keep it off the main thread.
        new Thread(() -> {
            File dir = new File(getCacheDir(), "picked");
            File[] old = dir.listFiles();
            if (old != null) for (File f : old) f.delete();
            dir.mkdirs();
            ArrayList<String> out = new ArrayList<>();
            for (Uri u : uris) {
                File f = new File(dir, name(u, out.size()));
                try (InputStream in = getContentResolver().openInputStream(u); OutputStream o = new FileOutputStream(f)) { copy(in, o); out.add(f.getPath()); } catch (Exception e) { f.delete(); }
            }
            Native.picked(out.toArray(new String[0]));
        }).start();
    }
    private String name(Uri u, int n) {
        String s = null;
        try (Cursor c = getContentResolver().query(u, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) { if (c != null && c.moveToFirst()) s = c.getString(0); } catch (Exception e) { }
        if (s == null || s.isEmpty() || s.equals(".") || s.equals("..")) s = "file" + n;
        return s.replace('/', '-').replace('\0', '-');
    }
    private static void copy(InputStream in, OutputStream out) throws java.io.IOException { byte[] b = new byte[128 * 1024]; for (int n; (n = in.read(b)) > 0; ) out.write(b, 0, n); }

    /** Puts a file in the phone's Downloads folder, where every file manager can see it. */
    static boolean keep(String path, String name) {
        android.content.ContentResolver r = PlayerService.app.getContentResolver();
        ContentValues v = new ContentValues();
        v.put(MediaStore.Downloads.DISPLAY_NAME, name);
        v.put(MediaStore.Downloads.MIME_TYPE, "application/octet-stream");
        v.put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS);
        v.put(MediaStore.Downloads.IS_PENDING, 1);
        Uri u = null;
        try {
            u = r.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v);
            try (InputStream in = new FileInputStream(path); OutputStream out = r.openOutputStream(u)) { copy(in, out); }
            v.clear();
            v.put(MediaStore.Downloads.IS_PENDING, 0);
            r.update(u, v, null, null);
            return true;
        } catch (Exception e) {
            if (u != null) r.delete(u, null, null);
            return false;
        }
    }
}
