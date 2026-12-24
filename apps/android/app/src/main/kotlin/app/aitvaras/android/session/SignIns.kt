package app.aitvaras.android.session

import androidx.compose.runtime.mutableStateMapOf
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.LoginRow
import uniffi.aitvaras_viewmodels.LoginStage
import uniffi.aitvaras_viewmodels.SignInCli

val LoginStage.ended get() = this != LoginStage.APPROVAL && this != LoginStage.STARTING && this != LoginStage.WAITING

/**
 * Sign-ins of a device's agents, started from this phone. The device's own
 * CLI signs in and keeps the login (D13); a code passes through and is kept
 * nowhere.
 */
class SignIns(private val session: Session, private val device: PairedDevice) {
    /** The approval card of each sign-in started here. */
    private val cards = mutableStateMapOf<String, String>()

    /** Why this phone can't take the browser's answer, by sign-in. */
    private val problems = mutableStateMapOf<String, String>()
    private val relaying = mutableSetOf<String>()
    private val opening = mutableSetOf<String>()

    val rows: List<LoginRow> get() = device.details?.logins.orEmpty()

    fun card(login: LoginRow): ApprovalCardView? = cards[login.id]?.let { id -> device.waitingCards.firstOrNull { it.id == id } }

    fun problem(login: LoginRow): String? = if (login.relaysCallback) problems[login.id] else null

    /** Without a way back the page would lead nowhere: the card offers the code instead. */
    fun offersBrowser(login: LoginRow) = problem(login) == null || !login.acceptsCode

    /** The first account of an agent has the agent's own name as its id; a sign-in leaves it out. */
    fun isBusy(cli: SignInCli, account: String?) = busy(rows, cli, account)

    fun start(cli: SignInCli, account: String?) = session.act {
        val request = device.core.startLogin(cli, account)
        cards[request.login] = request.card
    }

    /** Asks the device's CLIs again after a check that couldn't tell. */
    fun checkAgain() = session.act { device.core.retrySignInCheck() }

    /**
     * Opens the sign-in page. When it sends the browser back to `localhost`,
     * this phone listens there first and passes the answer to the device.
     */
    suspend fun open(login: LoginRow, browse: (String) -> Unit) {
        val link = login.link?.takeIf(::isWebLink) ?: return
        val port = login.callbackPort
        // A second tap while the first still opens the port would find it taken.
        if (login.id in opening) return
        if (login.relaysCallback && port != null && login.id !in relaying) {
            opening += login.id
            try {
                device.core.relayLogin(login.id, port)
                relaying += login.id
                problems.remove(login.id)
            } catch (error: kotlinx.coroutines.CancellationException) {
                throw error
            } catch (error: Exception) {
                problems[login.id] = error.words()
                return
            } finally {
                opening -= login.id
            }
        }
        browse(link)
    }

    fun paste(login: LoginRow, code: String) = session.act { device.core.pasteLoginCode(login.id, code.trim()) }

    fun cancel(login: LoginRow) = session.act { device.core.cancelLogin(login.id) }

    companion object {
        fun busy(rows: List<LoginRow>, cli: SignInCli, account: String?): Boolean {
            val first = when (cli) {
                SignInCli.CLAUDE_CODE -> "claude"
                SignInCli.CODEX -> "codex"
                SignInCli.GIT_HUB -> null
            }
            return rows.any { it.cli == cli && !it.stage.ended && (it.account ?: first) == (account ?: first) }
        }

        /** The other device sends the link, so only a web page opens, never another app's scheme. */
        fun isWebLink(link: String) = link.startsWith("https://")
    }
}
