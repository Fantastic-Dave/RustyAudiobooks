package dev.foredge.app;

import android.content.Context;
import android.os.Build;
import java.util.TimeZone;

/** The doorway to the Rust app. Everything else here only exists because Android requires Java classes for it. */
final class Native {
    static { System.loadLibrary("rustyaudiobooks"); }
    static final int PLAY = 1, PAUSE = 2, NEXT = 3, PREV = 4, FWD = 5, BACK = 6, SEEK = 7, SHAKE = 8, SPEED = 9, STOP = 10, NOISY = 11, TOGGLE = 12;

    static void start(Context c) {
        init(c.getFilesDir().getPath(), c.getCacheDir().getPath(), TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000, Build.MANUFACTURER, Build.MODEL, Build.VERSION.SDK_INT);
    }
    static native void init(String files, String cache, int tz, String maker, String model, int sdk);
    static native void command(int what, long arg);
    static native void playId(String id);
    static native void playSearch(String query);
    /** The browser came back from single sign-on. */
    static native void opened(String uri);
    /** An update wasn't installed. The text is empty when the person said no. */
    static native void installFailed(String why);
    /** Files chosen by the person, already copied into the app's own space. */
    static native void picked(String[] paths);
    /** Four strings per row: id, title, subtitle, "1" if it opens a list. */
    static native String[] browse(String node);
}
