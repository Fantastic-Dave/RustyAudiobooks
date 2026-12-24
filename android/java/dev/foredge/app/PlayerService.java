package dev.foredge.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaDescription;
import android.media.MediaMetadata;
import android.media.browse.MediaBrowser;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.net.ConnectivityManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.service.media.MediaBrowserService;
import android.util.Log;
import android.view.KeyEvent;
import java.util.ArrayList;
import java.util.List;

/** Keeps playback alive in the background and connects it to the lock screen, headsets and Android Auto. */
public class PlayerService extends MediaBrowserService implements SensorEventListener, AudioManager.OnAudioFocusChangeListener {
    static Context app;
    private static PlayerService me;
    private static final Handler ui = new Handler(Looper.getMainLooper());
    private static final String CHANNEL = "playback";

    // The latest state sent by the Rust side.
    private static String title = "", book = "", author = "", art = "";
    private static boolean active, playing, sleeping, loading;
    private static long pos, dur, at;
    private static float speed = 1f;

    private MediaSession session;
    private AudioFocusRequest focus;
    private boolean hasFocus, resumeOnGain, foreground, listening, noisyOn;
    private PowerManager.WakeLock wake;
    private Bitmap cover;
    private String coverPath = "";
    private long lastShake, firstJolt;
    private int jolts;

    /** Called from Rust, on any thread. */
    static void update(String t, String b, String a, String c, boolean act, boolean play, boolean load, boolean sleep, long p, long d, float s) {
        ui.post(() -> {
            title = t; book = b; author = a; art = c; active = act; playing = play; loading = load; sleeping = sleep; pos = p; dur = d; speed = s; at = SystemClock.elapsedRealtime();
            if (me != null) me.refresh();
            else if (act && play && app != null) {
                try { app.startForegroundService(new Intent(app, PlayerService.class)); } catch (Exception e) { Log.w("RustyAudiobooks", "Couldn't start the playback service", e); }
            }
        });
    }
    static boolean metered() { ConnectivityManager c = app == null ? null : app.getSystemService(ConnectivityManager.class); return c != null && c.isActiveNetworkMetered(); }
    static void share(String text) {
        ui.post(() -> { try { Intent i = new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text); app.startActivity(Intent.createChooser(i, "Share report").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)); } catch (Exception e) { Log.w("RustyAudiobooks", e); } });
    }

    @Override public void onCreate() {
        super.onCreate();
        app = getApplicationContext();
        Native.start(this);
        me = this;
        getSystemService(NotificationManager.class).createNotificationChannel(new NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW));
        wake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "RustyAudiobooks:playback");
        wake.setReferenceCounted(false);
        session = new MediaSession(this, "RustyAudiobooks");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { Native.command(Native.PLAY, 0); }
            @Override public void onPause() { resumeOnGain = false; Native.command(Native.PAUSE, 0); }
            @Override public void onStop() { Native.command(Native.PAUSE, 0); }
            @Override public void onSkipToNext() { Native.command(Native.NEXT, 0); }
            @Override public void onSkipToPrevious() { Native.command(Native.PREV, 0); }
            @Override public void onFastForward() { Native.command(Native.FWD, 0); }
            @Override public void onRewind() { Native.command(Native.BACK, 0); }
            @Override public void onSeekTo(long ms) { Native.command(Native.SEEK, ms); }
            @Override public void onSetPlaybackSpeed(float v) { Native.command(Native.SPEED, (long) (v * 1000)); }
            @Override public void onPlayFromMediaId(String id, Bundle x) { Native.playId(id); }
            @Override public void onPlayFromSearch(String q, Bundle x) { Native.playSearch(q == null ? "" : q); }
            @Override public void onCustomAction(String a, Bundle x) { Native.command(a.equals("fwd") ? Native.FWD : Native.BACK, 0); }
            @Override public boolean onMediaButtonEvent(Intent i) {
                KeyEvent k = i.getParcelableExtra(Intent.EXTRA_KEY_EVENT);
                // On most headsets the track buttons are the only ones besides play, and jumping back
                // 30 seconds is what a listener wants from them far more often than a new chapter.
                if (k != null && k.getAction() == KeyEvent.ACTION_DOWN) {
                    if (k.getKeyCode() == KeyEvent.KEYCODE_MEDIA_NEXT) { Native.command(Native.FWD, 0); return true; }
                    if (k.getKeyCode() == KeyEvent.KEYCODE_MEDIA_PREVIOUS) { Native.command(Native.BACK, 0); return true; }
                }
                return super.onMediaButtonEvent(i);
            }
        });
        Intent open = new Intent(this, MainActivity.class);
        session.setSessionActivity(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE));
        session.setActive(true);
        setSessionToken(session.getSessionToken());
    }

    @Override public int onStartCommand(Intent i, int flags, int id) {
        // Android stops an app that promises a foreground service and doesn't show one, so do this first.
        show(true);
        String a = i == null ? null : i.getAction();
        if (a != null) {
            switch (a) {
                case "toggle": Native.command(Native.TOGGLE, 0); break;
                case "back": Native.command(Native.BACK, 0); break;
                case "fwd": Native.command(Native.FWD, 0); break;
                case "stop": Native.command(Native.STOP, 0); break;
                case Intent.ACTION_MEDIA_BUTTON: session.getController().dispatchMediaButtonEvent((KeyEvent) i.getParcelableExtra(Intent.EXTRA_KEY_EVENT)); break;
            }
        }
        refresh();
        return START_NOT_STICKY;
    }

    private void refresh() {
        if (!active) { release(); foreground = false; stopForeground(STOP_FOREGROUND_REMOVE); session.setPlaybackState(new PlaybackState.Builder().setActions(PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PLAY_FROM_MEDIA_ID | PlaybackState.ACTION_PLAY_FROM_SEARCH).setState(PlaybackState.STATE_NONE, 0, 1f).build()); stopSelf(); return; }
        if (!coverPath.equals(art)) {
            coverPath = art;
            BitmapFactory.Options o = new BitmapFactory.Options();
            o.inPreferredConfig = Bitmap.Config.RGB_565;
            cover = art.isEmpty() ? null : BitmapFactory.decodeFile(art, o);
        }
        MediaMetadata.Builder m = new MediaMetadata.Builder().putString(MediaMetadata.METADATA_KEY_TITLE, title).putString(MediaMetadata.METADATA_KEY_ARTIST, book.equals(title) ? author : book).putString(MediaMetadata.METADATA_KEY_ALBUM, book).putLong(MediaMetadata.METADATA_KEY_DURATION, dur);
        if (cover != null) m.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, cover);
        session.setMetadata(m.build());
        long acts = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_SEEK_TO | PlaybackState.ACTION_FAST_FORWARD | PlaybackState.ACTION_REWIND | PlaybackState.ACTION_STOP | PlaybackState.ACTION_PLAY_FROM_MEDIA_ID | PlaybackState.ACTION_PLAY_FROM_SEARCH;
        session.setPlaybackState(new PlaybackState.Builder().setActions(acts)
            .addCustomAction(new PlaybackState.CustomAction.Builder("back", "Skip back", R.drawable.ic_back).build())
            .addCustomAction(new PlaybackState.CustomAction.Builder("fwd", "Skip forward", R.drawable.ic_fwd).build())
            .setState(playing ? (loading ? PlaybackState.STATE_BUFFERING : PlaybackState.STATE_PLAYING) : PlaybackState.STATE_PAUSED, pos, playing && !loading ? speed : 0f, at).build());
        if (playing) hold(); else release();
        show(playing);
        shakes(sleeping && playing);
    }

    private PendingIntent action(String a, int n) { return PendingIntent.getService(this, n, new Intent(this, PlayerService.class).setAction(a), PendingIntent.FLAG_IMMUTABLE); }
    private Notification.Action button(int icon, String label, String a, int n) { return new Notification.Action.Builder(Icon.createWithResource(this, icon), label, action(a, n)).build(); }
    private void show(boolean front) {
        Notification.Builder b = new Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_note).setContentTitle(title.isEmpty() ? "RustyAudiobooks" : title).setContentText(book.equals(title) ? author : book).setVisibility(Notification.VISIBILITY_PUBLIC).setOngoing(playing).setShowWhen(false).setCategory(Notification.CATEGORY_TRANSPORT)
            .setContentIntent(PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE)).setDeleteIntent(action("stop", 4))
            .addAction(button(R.drawable.ic_back, "Skip back", "back", 1)).addAction(playing ? button(R.drawable.ic_pause, "Pause", "toggle", 2) : button(R.drawable.ic_play, "Play", "toggle", 2)).addAction(button(R.drawable.ic_fwd, "Skip forward", "fwd", 3))
            .setStyle(new Notification.MediaStyle().setMediaSession(session.getSessionToken()).setShowActionsInCompactView(0, 1, 2));
        if (cover != null) b.setLargeIcon(cover);
        try {
            if (front) { startForeground(1, b.build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK); foreground = true; }
            else { if (foreground) { stopForeground(STOP_FOREGROUND_DETACH); foreground = false; } getSystemService(NotificationManager.class).notify(1, b.build()); }
        } catch (Exception e) { Log.w("RustyAudiobooks", "Couldn't show the playback notification", e); }
    }

    private void hold() {
        if (!wake.isHeld()) wake.acquire();
        if (!noisyOn) { registerReceiver(noisy, new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)); noisyOn = true; }
        if (hasFocus) return;
        if (focus == null) focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build()).setWillPauseWhenDucked(true).setOnAudioFocusChangeListener(this, ui).build();
        if (getSystemService(AudioManager.class).requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) hasFocus = true;
        else Native.command(Native.PAUSE, 0); // On a call, for instance.
    }
    private void release() {
        if (wake.isHeld()) wake.release();
        if (noisyOn) { unregisterReceiver(noisy); noisyOn = false; }
        if (hasFocus && !resumeOnGain) { getSystemService(AudioManager.class).abandonAudioFocusRequest(focus); hasFocus = false; }
    }
    @Override public void onAudioFocusChange(int change) {
        switch (change) {
            case AudioManager.AUDIOFOCUS_GAIN: hasFocus = true; if (resumeOnGain) { resumeOnGain = false; Native.command(Native.PLAY, 0); } break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT: case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK: if (playing) { resumeOnGain = true; Native.command(Native.PAUSE, 0); } break;
            case AudioManager.AUDIOFOCUS_LOSS: resumeOnGain = false; hasFocus = false; Native.command(Native.PAUSE, 0); break;
        }
    }
    private final BroadcastReceiver noisy = new BroadcastReceiver() { @Override public void onReceive(Context c, Intent i) { Native.command(Native.NOISY, 0); } };

    private void shakes(boolean on) {
        if (on == listening) return;
        SensorManager s = getSystemService(SensorManager.class);
        Sensor a = s == null ? null : s.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
        if (a == null) return;
        if (on) s.registerListener(this, a, SensorManager.SENSOR_DELAY_UI); else s.unregisterListener(this);
        listening = on;
    }
    @Override public void onSensorChanged(SensorEvent e) {
        double g = Math.sqrt(e.values[0] * e.values[0] + e.values[1] * e.values[1] + e.values[2] * e.values[2]) / SensorManager.GRAVITY_EARTH;
        long now = SystemClock.elapsedRealtime();
        if (g < 1.9 || now - lastShake < 2500) return;
        // Three jolts within a second: a deliberate shake, not a knock on the bedside table.
        if (now - firstJolt > 1000) { firstJolt = now; jolts = 0; }
        if (++jolts >= 3) { jolts = 0; lastShake = now; Native.command(Native.SHAKE, 0); }
    }
    @Override public void onAccuracyChanged(Sensor s, int a) {}

    // Android Auto and other media browsers.
    @Override public BrowserRoot onGetRoot(String pkg, int uid, Bundle hints) { return new BrowserRoot("root", null); }
    @Override public void onLoadChildren(String parent, Result<List<MediaBrowser.MediaItem>> result) {
        result.detach();
        new Thread(() -> {
            List<MediaBrowser.MediaItem> out = new ArrayList<>();
            String[] r = Native.browse(parent);
            for (int i = 0; r != null && i + 3 < r.length; i += 4)
                out.add(new MediaBrowser.MediaItem(new MediaDescription.Builder().setMediaId(r[i]).setTitle(r[i + 1]).setSubtitle(r[i + 2]).build(), r[i + 3].equals("1") ? MediaBrowser.MediaItem.FLAG_BROWSABLE : MediaBrowser.MediaItem.FLAG_PLAYABLE));
            result.sendResult(out);
        }).start();
    }
    @Override public void onTaskRemoved(Intent i) { if (!playing) { getSystemService(NotificationManager.class).cancel(1); stopSelf(); } }
    @Override public void onDestroy() { shakes(false); resumeOnGain = false; release(); session.release(); me = null; super.onDestroy(); }
}
