package app.aitvaras.android.device

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import app.aitvaras.android.AitvarasApp
import app.aitvaras.android.MainActivity
import app.aitvaras.android.R
import app.aitvaras.android.session.contained
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/**
 * Keeps the app running while it isn't on screen, so its connection to the
 * user's devices stays and a chat that needs them can say so (android.md,
 * "Notifications"). The connection itself is the core's; this only keeps
 * Android from ending it, and has the core look again when the phone changes
 * networks or slept for long.
 */
class StayConnected : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate + contained {})
    private val connectivity get() = getSystemService(ConnectivityManager::class.java)

    private val networks = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            scope.launch { look() }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        running = this
        connectivity.registerDefaultNetworkCallback(networks)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            startForeground(ID, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } catch (_: RuntimeException) {
            // Android restarted it at a moment it doesn't allow it. The next look or the open app tries again.
            stopSelf()
            return START_NOT_STICKY
        }
        // Switched off before it got here. Android insists on the line above first.
        if (!wanted) {
            stopSelf()
            return START_NOT_STICKY
        }
        look()
        return START_STICKY
    }

    override fun onDestroy() {
        running = null
        connectivity.unregisterNetworkCallback(networks)
        getSystemService(AlarmManager::class.java).cancel(nextLook(this))
        scope.cancel()
        super.onDestroy()
    }

    /** Awake just long enough for the devices to answer. */
    private fun look() {
        // A sleeping phone's timers stand still, so without this a connection that died in the night stays unnoticed.
        getSystemService(AlarmManager::class.java)
            .setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + LOOK_EVERY_MS, nextLook(this))
        val app = application as? AitvarasApp ?: return
        if (app.session == null) return
        val awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "aitvaras:look")
        awake.acquire(LOOK_MS)
        scope.launch {
            try {
                app.lookForNews()
            } finally {
                if (awake.isHeld) awake.release()
            }
        }
    }

    private fun notification(): Notification {
        val channel = NotificationChannel(CHANNEL, "Connection", NotificationManager.IMPORTANCE_LOW)
        channel.setShowBadge(false)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Staying connected").setContentText("So a chat can tell you when it needs you.")
            .setContentIntent(PendingIntent.getActivity(this, ID, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
            .setOngoing(true).build()
    }

    companion object {
        private const val ID = 1
        private const val CHANNEL = "connection"
        private const val LOOK_EVERY_MS = 15 * 60_000L

        /** The core gives up after about 12 s. */
        private const val LOOK_MS = 15_000L
        private const val KEPT = "stay-connected"
        private const val ON = "on"

        private var running: StayConnected? = null

        /** False once it was switched off in this process. */
        private var wanted = true

        private fun kept(context: Context) = context.getSharedPreferences(KEPT, Context.MODE_PRIVATE)

        /** Switches it on or off, also for the next start of the phone. */
        fun set(context: Context, on: Boolean) {
            wanted = on
            kept(context).edit().putBoolean(ON, on).apply()
            if (on) start(context) else running?.stopSelf()
        }

        private fun start(context: Context) {
            if (running != null) return
            try {
                context.startForegroundService(Intent(context, StayConnected::class.java))
            } catch (_: IllegalStateException) {
                // Not while the app is in the background. The open app or the next look tries again.
            }
        }

        /** The phone or the app started again, or it is time to look. */
        internal fun again(context: Context) {
            if (!kept(context).getBoolean(ON, false)) return
            running?.look() ?: start(context)
        }

        private fun nextLook(context: Context) =
            PendingIntent.getBroadcast(context, ID, Intent(context, StayConnectedAgain::class.java), PendingIntent.FLAG_IMMUTABLE)

        /**
         * Whether the user took the app out of battery saving. Android itself lets the network through to a sleeping
         * phone for a service like this one, but some makers' phones stop such apps all the same.
         */
        fun isUnrestricted(context: Context) = context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

        /** Android's own question for that. */
        @SuppressLint("BatteryLife") // Hearing from the user's devices is what the app is for.
        fun askUnrestricted(activity: Activity) =
            activity.startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.fromParts("package", activity.packageName, null)))
    }
}

/** After a restart of the phone or an update of the app, and for the look every few minutes. */
class StayConnectedAgain : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = StayConnected.again(context)
}
