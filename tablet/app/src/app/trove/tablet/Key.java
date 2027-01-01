package app.trove.tablet;

import android.content.Context;
import android.content.pm.PackageManager;
import android.os.UserManager;
import android.util.Log;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.security.GeneralSecurityException;
import java.security.SecureRandom;
import java.util.Base64;

import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.PBEKeySpec;

/**
 * The pattern, kept by Android itself: what is stored on the tablet stays
 * encrypted until it is drawn after a start, and guessing is slowed down by the
 * tablet's security chip. Android knows it as a PIN: the dots, numbered like a
 * keypad. Where that cannot be (another Android, or a chip that does not answer
 * this one) the app keeps a hash itself and only hides the page.
 *
 * Not for the main thread: checking takes a moment.
 */
final class Key {
    /** Right, or wrong, or wrong too often: then how long to wait. */
    static final long RIGHT = 0, WRONG = -1;

    private Key() {}

    static boolean real(Context c) {
        return c.checkSelfPermission("android.permission.ACCESS_KEYGUARD_SECURE_STORAGE")
                == PackageManager.PERMISSION_GRANTED && !(open(c) && Store.is(c, "own pattern"));
    }

    static boolean exists(Context c) {
        if (!real(c)) return kept(c) != null;
        try {
            Object utils = utils(c);
            return (boolean) utils.getClass().getMethod("isSecure", int.class).invoke(utils, 0);
        } catch (ReflectiveOperationException e) {
            Log.e("Trove", "no lock", e);
            return false;
        }
    }

    /** False before the pattern is drawn for the first time after a start. */
    static boolean open(Context c) {
        return c.getSystemService(UserManager.class).isUserUnlocked();
    }

    static long check(Context c, String cells) {
        if (!real(c)) return hash(cells, kept(c)).equals(kept(c)) ? RIGHT : WRONG;
        try {
            Object utils = utils(c), pin = pin(cells);
            Class<?> progress = Class.forName("com.android.internal.widget.LockPatternUtils$CheckCredentialProgressCallback");
            Method check = utils.getClass().getMethod("checkCredential", pin.getClass(), int.class, progress);
            return (boolean) check.invoke(utils, pin, 0, null) ? RIGHT : WRONG;
        } catch (InvocationTargetException e) {
            Throwable why = e.getCause();
            try {
                return Math.max(1000, (int) why.getClass().getMethod("getTimeoutMs").invoke(why));
            } catch (ReflectiveOperationException other) {
                Log.e("Trove", "the lock did not answer", why);
                return WRONG;
            }
        } catch (ReflectiveOperationException e) {
            Log.e("Trove", "no lock", e);
            return WRONG;
        }
    }

    /** `old` is null when there is none yet. */
    static boolean change(Context c, String old, String cells) {
        if (real(c)) {
            if (replace(c, old, cells) && check(c, cells) == RIGHT) return true;
            if (old != null) return false;
            // The chip does not take it, or not back: better the app's own lock than none.
            replace(c, cells, null);
            Store.set(c, "own pattern", true);
        }
        byte[] salt = new byte[16];
        new SecureRandom().nextBytes(salt);
        return Store.of(c).edit()
                .putString("pattern", hash(cells, Base64.getEncoder().encodeToString(salt) + ":")).commit();
    }

    private static boolean replace(Context c, String old, String cells) {
        try {
            Object utils = utils(c), pin = pin(cells), before = pin(old);
            Method set = utils.getClass().getMethod("setLockCredential", pin.getClass(), pin.getClass(), int.class);
            return (boolean) set.invoke(utils, pin, before, 0);
        } catch (ReflectiveOperationException e) {
            Log.e("Trove", "the pattern was not kept", e);
            return false;
        }
    }

    private static Object utils(Context c) throws ReflectiveOperationException {
        return Class.forName("com.android.internal.widget.LockPatternUtils").getConstructor(Context.class).newInstance(c);
    }

    private static Object pin(String cells) throws ReflectiveOperationException {
        Class<?> kind = Class.forName("com.android.internal.widget.LockscreenCredential");
        return cells == null ? kind.getMethod("createNone").invoke(null)
                : kind.getMethod("createPin", CharSequence.class).invoke(null, cells);
    }

    private static String kept(Context c) {
        return open(c) ? Store.of(c).getString("pattern", null) : null;
    }

    private static String hash(String cells, String kept) {
        if (kept == null) return "";
        String salt = kept.substring(0, kept.indexOf(':'));
        try {
            PBEKeySpec spec = new PBEKeySpec(cells.toCharArray(), Base64.getDecoder().decode(salt), 120_000, 256);
            byte[] made = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).getEncoded();
            return salt + ":" + Base64.getEncoder().encodeToString(made);
        } catch (GeneralSecurityException e) {
            throw new IllegalStateException(e);
        }
    }
}
