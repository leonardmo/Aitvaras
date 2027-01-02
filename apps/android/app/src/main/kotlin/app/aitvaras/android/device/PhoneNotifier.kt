package app.aitvaras.android.device

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.PowerManager
import app.aitvaras.android.MainActivity
import app.aitvaras.android.R
import uniffi.aitvaras_ffi.NotificationRequest
import uniffi.aitvaras_ffi.NotificationSink
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary

/**
 * Posts notifications (android.md, "Notifications"). They never carry an
 * Approve button and never the command: the user answers on the card, which
 * shows everything the approval covers.
 */
class PhoneNotifier(private val context: Context) : NotificationSink {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        manager.createNotificationChannels(
            listOf(
                NotificationChannel(NEEDS_YOU, "Needs you", NotificationManager.IMPORTANCE_HIGH).apply { setShowBadge(false) },
                NotificationChannel(CHATS, "Chats", NotificationManager.IMPORTANCE_DEFAULT).apply { setShowBadge(false) },
                NotificationChannel(FILES, "Files", NotificationManager.IMPORTANCE_DEFAULT).apply { setShowBadge(false) },
                NotificationChannel(NUMBER, "Number on the icon", NotificationManager.IMPORTANCE_LOW),
            ),
        )
        // Whether a channel counts on the icon can't be changed once it exists.
        for (old in listOf("needs-you", "chats")) manager.deleteNotificationChannel(old)
    }

    /** What this phone's own core says, such as a device that waits to join. */
    override fun post(notification: NotificationRequest) {
        // A file that arrived: pressing it opens the file (D51).
        val file = FileNotice.of(notification.id)
        if (file != null) return show(
            notification.id, FILES, notification.title, notification.body,
            Intent(context, MainActivity::class.java).putExtra(DEVICE, file.device).putExtra(FILE, file.id), locked = "A file arrived",
        )
        show(notification.id, if (notification.needsYou) NEEDS_YOU else CHATS, notification.title, notification.body, page(notification.id), locked = "News from your devices")
    }

    /** A message that couldn't be delivered is kept in Activity. */
    private fun page(id: String) = if (id.startsWith("undelivered-")) Intent(context, MainActivity::class.java).putExtra(ACTIVITY, true) else null

    override fun takeDown(id: String) = manager.cancel(id, 0)

    /** A device that asked to join doesn't wait any more. The core names the notification this way. */
    fun withdrawWaiting(device: String) = manager.cancel("device-waiting-$device", 0)

    /** After a start: what was shown before for [device] goes, unless the device still [asks]. */
    fun withdrawEndedAsks(device: String, asks: Set<String>) {
        val prefix = "device-asks-$device-"
        for (shown in manager.activeNotifications) {
            val asker = shown.tag?.takeIf { it.startsWith(prefix) }?.removePrefix(prefix) ?: continue
            if (asker !in asks) withdrawAsk(device, asker)
        }
    }

    /** [asker]'s request to use [device] was answered or ended. The core names the notification this way. */
    fun withdrawAsk(device: String, asker: String) = manager.cancel("device-asks-$device-$asker", 0)

    /** News of a chat on a paired device. [quietIfShown]: no second alert when the notification is still there. */
    fun post(device: String, deviceName: String, chat: ChatSummary, quietIfShown: Boolean = false) {
        val text = when (chat.state) {
            ChatState.NEEDS_YOU -> "Needs you on $deviceName"
            ChatState.FAILED -> "Failed on $deviceName"
            ChatState.STOPPED -> "Stopped on $deviceName"
            else -> "Finished on $deviceName"
        }
        val open = Intent(context, MainActivity::class.java).putExtra(DEVICE, device).putExtra(CHAT, chat.id)
        show(id(device, chat.id), if (chat.state == ChatState.NEEDS_YOU) NEEDS_YOU else CHATS, chat.title, text, open, if (chat.state == ChatState.NEEDS_YOU) "A chat needs you" else "News from a chat", quietIfShown)
    }

    /** Until the returned function is called: a sleeping phone's timers stand still, so a notification that waits would wait on. */
    fun stayAwake(): () -> Unit {
        val awake = context.getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "aitvaras:notify")
        awake.acquire(AWAKE_MS)
        return { if (awake.isHeld) awake.release() }
    }

    /** While a file is on its way here: a phone that sleeps would stop in the middle. */
    private val fileLock by lazy {
        context.getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "aitvaras:file").apply { setReferenceCounted(false) }
    }

    fun fileArrives(arriving: Boolean) {
        if (arriving) fileLock.acquire(FILE_MS) else if (fileLock.isHeld) fileLock.release()
    }

    /**
     * How many answers are waited for, on the icon where the launcher shows it. Launchers take it from a notification, so a
     * silent one carries it. The others stay out of the count: they come late, and some are about chats that finished.
     */
    fun number(waiting: Int) {
        if (waiting == 0) return manager.cancel(NUMBER, 0)
        if (!mayPost) return
        val tap = PendingIntent.getActivity(context, NUMBER.hashCode(), Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        manager.notify(
            NUMBER, 0,
            builder(NUMBER).setContentTitle(if (waiting == 1) "1 answer needed" else "$waiting answers needed").setNumber(waiting).setContentIntent(tap)
                .setOnlyAlertOnce(true).setVisibility(Notification.VISIBILITY_PUBLIC).build(),
        )
    }

    private val mayPost get() = Build.VERSION.SDK_INT < 33 || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    fun withdraw(device: String, chat: String) = manager.cancel(id(device, chat), 0)

    private fun show(id: String, channel: String, title: String, text: String, open: Intent?, locked: String, quietIfShown: Boolean = false) {
        if (!mayPost) return
        // One request code per subject, or Android would open the last chat from every notification.
        val tap = PendingIntent.getActivity(
            context, id.hashCode(), open ?: Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val hidden = builder(channel).setContentTitle(locked).build()
        manager.notify(
            id, 0,
            builder(channel).setContentTitle(title).setContentText(text).setContentIntent(tap).setAutoCancel(true).setOnlyAlertOnce(quietIfShown)
                .setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(hidden).build(),
        )
    }

    private fun builder(channel: String) = Notification.Builder(context, channel).setSmallIcon(R.drawable.ic_notification)

    companion object {
        const val DEVICE = "device"
        const val CHAT = "chat"
        const val ACTIVITY = "activity"
        const val FILE = "file"
        private const val NEEDS_YOU = "needs-you-2"
        private const val CHATS = "chats-2"
        private const val FILES = "files"
        private const val NUMBER = "number"

        /** As long as the core tries to get one file. */
        private const val FILE_MS = 30 * 60 * 1000L

        /** A bit longer than the core lets a notification wait. */
        private const val AWAKE_MS = 130_000L

        /** What Settings says while Android keeps notifications back: all of them, or those of a chat that waits. */
        fun keptBack(context: Context): Pair<String, String>? {
            val manager = context.getSystemService(NotificationManager::class.java)
            return when {
                !manager.areNotificationsEnabled() -> "Android doesn't allow notifications" to "You don't hear when a chat needs you. Allow them in Android's settings."
                manager.getNotificationChannel(NEEDS_YOU)?.importance == NotificationManager.IMPORTANCE_NONE ->
                    "“Needs you” is off in Android" to "You don't hear when a chat needs you. Turn it on in Android's settings."
                else -> null
            }
        }

        private fun id(device: String, chat: String) = "chat-$device-$chat"
    }
}

/** The notification about a file that arrived: the core's ID for it names the file. */
data class FileNotice(val device: String, val id: String) {
    companion object {
        fun of(notification: String): FileNotice? {
            val parts = notification.split("-", limit = 3)
            return if (parts.size == 3 && parts[0] == "file") FileNotice(parts[1], parts[2]) else null
        }
    }
}
