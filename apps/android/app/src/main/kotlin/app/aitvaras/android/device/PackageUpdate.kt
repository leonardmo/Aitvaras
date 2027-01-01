package app.aitvaras.android.device

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import app.aitvaras.android.AitvarasApp
import app.aitvaras.android.session.Updates
import java.io.File
import java.security.MessageDigest

/** What counts about a package before it may replace this app. */
data class PackageFacts(val name: String, val version: String?, val code: Long, val signers: Set<String>) {
    /**
     * Why [new] may not replace this one, or null. Android refuses another certificate and an older version too; here the
     * user gets to know before Android asks anything, and nothing leaves it to one check.
     */
    fun refuses(new: PackageFacts?, approved: String): String? = when {
        new == null -> "the downloaded file isn't an Android app."
        new.name != name -> "the downloaded app isn't Aitvaras."
        signers.isEmpty() || new.signers != signers -> "the downloaded app is signed with another certificate than this one."
        new.version != approved -> "the downloaded app is another version than the one you approved."
        new.code <= code -> "the downloaded app isn't newer than this one."
        else -> null
    }
}

/** This app's half of an update (D32): the last checks, and the handover to Android's installer. */
interface Installer {
    /** Android lets this app hand over packages. The user allows it once, in Android's settings. */
    val isAllowed: Boolean

    /** Opens the page where the user allows it. */
    fun askToBeAllowed()

    /** Checks the package at [path] and gives it to Android, or says why not. Blocks; not for the main thread. */
    fun install(path: String, approved: String): String?

    /** Whether [session] is the package given to Android last. An older one that is thrown away answers too. */
    fun isCurrent(session: Int): Boolean
}

class AndroidInstaller(
    private val context: Context,
    private val read: (String, PackageManager.PackageInfoFlags) -> PackageInfo? = context.packageManager::getPackageArchiveInfo,
) : Installer {
    private val packages get() = context.packageManager

    /** Written by a thread of the core, read on the main thread. */
    @Volatile
    private var current: Int? = null

    override fun isCurrent(session: Int) = session == current

    override val isAllowed get() = packages.canRequestPackageInstalls()

    override fun askToBeAllowed() {
        val page = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.fromParts("package", context.packageName, null))
        context.startActivity(page.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    override fun install(path: String, approved: String): String? {
        val flags = PackageManager.PackageInfoFlags.of(PackageManager.GET_SIGNING_CERTIFICATES.toLong())
        val own = packages.getPackageInfo(context.packageName, flags).facts() ?: return "this copy of Aitvaras has no signature."
        // The first Android 13 reads a file's certificates only for the old flag.
        @Suppress("DEPRECATION")
        val both = PackageManager.PackageInfoFlags.of((PackageManager.GET_SIGNING_CERTIFICATES or PackageManager.GET_SIGNATURES).toLong())
        own.refuses(read(path, both)?.facts(), approved)?.let { return it }
        val installer = packages.packageInstaller
        // What an earlier try left behind.
        current = null
        for (old in installer.mySessions) runCatching { installer.abandonSession(old.sessionId) }
        val file = File(path)
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(context.packageName)
            setSize(file.length())
            // Never without the user, also where Android would let an app replace itself quietly.
            setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
        }
        val id = installer.createSession(params)
        current = id
        try {
            installer.openSession(id).use { session ->
                session.openWrite("aitvaras", 0, file.length()).use { out ->
                    file.inputStream().use { it.copyTo(out) }
                    session.fsync(out)
                }
                session.commit(answers(id).intentSender)
            }
        } catch (error: Exception) {
            runCatching { installer.abandonSession(id) }
            throw error
        }
        return null
    }

    /** Android fills in how it went, so it has to be changeable; it names the receiver, which nobody outside can reach. */
    private fun answers(id: Int) = PendingIntent.getBroadcast(
        context, id, Intent(context, InstallAnswer::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
    )

    private fun PackageInfo.facts(): PackageFacts? {
        val signing = signingInfo ?: return null
        // Who signs it now. An older certificate it was once signed with doesn't count.
        val signers = signing.apkContentsSigners.orEmpty().map { signer ->
            MessageDigest.getInstance("SHA-256").digest(signer.toByteArray()).joinToString("") { "%02x".format(it) }
        }
        return PackageFacts(packageName, versionName, longVersionCode, signers.toSet())
    }
}

/** What Android's installer says: it wants to ask the user, or it didn't work. After a success this process is gone. */
class InstallAnswer : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        (context.applicationContext as? AitvarasApp)?.session?.updates?.let { tell(it, intent) }
    }

    companion object {
        fun tell(updates: Updates, intent: Intent) {
            if (!updates.isCurrent(intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1))) return
            when (val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
                PackageInstaller.STATUS_PENDING_USER_ACTION -> intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)?.let(updates::androidAsks)
                PackageInstaller.STATUS_SUCCESS -> {}
                else -> updates.androidRefused(words(status))
            }
        }

        /** Null: the user said no. */
        fun words(status: Int): String? = when (status) {
            PackageInstaller.STATUS_FAILURE_ABORTED -> null
            PackageInstaller.STATUS_FAILURE_STORAGE -> "there isn't enough space on this phone."
            PackageInstaller.STATUS_FAILURE_BLOCKED -> "Android or a security app on this phone blocked it."
            PackageInstaller.STATUS_FAILURE_CONFLICT -> "it doesn't fit the copy that is installed."
            PackageInstaller.STATUS_FAILURE_INCOMPATIBLE -> "it doesn't run on this phone."
            PackageInstaller.STATUS_FAILURE_INVALID -> "Android couldn't read it."
            PackageInstaller.STATUS_FAILURE_TIMEOUT -> "Android took too long."
            else -> "Android didn't install it."
        }
    }
}

/** How this build updates, from its manifest (apps/android/app/build.gradle.kts). Only a release has a key. */
data class UpdateSource(val key: String, val testFeed: String?) {
    companion object {
        fun of(context: Context): UpdateSource? {
            val flags = PackageManager.ApplicationInfoFlags.of(PackageManager.GET_META_DATA.toLong())
            val data = context.packageManager.getApplicationInfo(context.packageName, flags).metaData ?: return null
            val key = data.getString("app.aitvaras.update-key").orEmpty()
            return if (key.isEmpty()) null else UpdateSource(key, data.getString("app.aitvaras.test-feed")?.ifEmpty { null })
        }
    }
}
