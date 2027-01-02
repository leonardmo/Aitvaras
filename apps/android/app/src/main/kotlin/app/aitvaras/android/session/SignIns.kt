package app.aitvaras.android.session

import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.LoginRow
import uniffi.aitvaras_viewmodels.LoginStage
import uniffi.aitvaras_viewmodels.SignInCli
import uniffi.aitvaras_viewmodels.SignInState

val LoginStage.ended get() = this != LoginStage.APPROVAL && this != LoginStage.STARTING && this != LoginStage.WAITING

/** An account of a device, as its sign-ins name it. An agent's first account goes by the agent's own name or by none. */
class SignInSpot(val cli: SignInCli, asked: String?) {
    val account = asked ?: first(cli)

    fun isSigned(login: LoginRow) = login.cli == cli && (login.account ?: first(cli)) == account

    override fun equals(other: Any?) = other is SignInSpot && other.cli == cli && other.account == account
    override fun hashCode() = 31 * cli.hashCode() + account.hashCode()

    private companion object {
        fun first(cli: SignInCli) = when (cli) {
            SignInCli.CLAUDE_CODE -> "claude"
            SignInCli.CODEX -> "codex"
            SignInCli.GIT_HUB, SignInCli.GIT_LAB -> null
        }
    }
}

/**
 * What went wrong outside the CLI's own sign-in: the device didn't answer, a code was refused. [login] is the sign-in it is
 * about, or null when none could start; [after] is then the account's last one, since a newer one came through after all.
 */
data class SignInProblem(val text: String, val login: String? = null, val after: String? = null)

/**
 * What an account's row shows about signing in: the sign-in in progress, or why the last one didn't work. How older ones went
 * is nobody's business (devices-and-sign-in.md, "Signing in an agent"); an older device still sends them.
 */
data class AccountSignIn(
    val login: LoginRow? = null,
    val problem: String? = null,
    /** The device couldn't tell whether it is signed in, or read its models: Try Again asks its CLI again and starts no sign-in. */
    val checksAgain: Boolean = false,
) {
    companion object {
        /** [unchecked]: why the device couldn't tell its state. [unlisted]: why it couldn't read the account's models. */
        fun of(spot: SignInSpot, state: SignInState, unchecked: String?, unlisted: String?, logins: List<LoginRow>, problem: SignInProblem?): AccountSignIn {
            val own = logins.filter(spot::isSigned)
            own.lastOrNull { !it.stage.ended }?.let { open -> return AccountSignIn(open, problem?.text.takeIf { problem?.login == open.id }) }
            if (state == SignInState.SIGNED_IN) return AccountSignIn(problem = unlisted, checksAgain = unlisted != null)
            if (unchecked != null) return AccountSignIn(problem = unchecked, checksAgain = true)
            val last = own.lastOrNull()
            val couldntStart = problem?.takeIf { it.login == null && (last == null || last.id == it.after) }?.text
            return AccountSignIn(problem = couldntStart ?: last?.let(::failure))
        }

        /** Cancelled and finished ones have nothing left to say. */
        private fun failure(login: LoginRow) = when (login.stage) {
            LoginStage.FAILED -> login.message ?: "The sign-in didn't work."
            LoginStage.EXPIRED -> login.message ?: "The sign-in took too long. Start it again."
            else -> null
        }
    }
}

/** Where the button leads: the page for the code can be another site. */
fun LoginRow.site(forCode: Boolean): String? {
    val page = fallbackLink
    return if (forCode && page != null) runCatching { java.net.URI(page).host }.getOrNull() else linkHost.takeIf { link != null }
}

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

    /** What went wrong outside the CLI, and the sign-ins asked for that aren't in the list yet, by account. */
    private val failures = mutableStateMapOf<SignInSpot, SignInProblem>()
    private val starting = mutableStateMapOf<SignInSpot, Unit>()

    fun isStarting(spot: SignInSpot) = spot in starting

    fun of(spot: SignInSpot, state: SignInState, unchecked: String?, unlisted: String? = null) =
        AccountSignIn.of(spot, state, unchecked, unlisted, rows, failures[spot])

    fun start(spot: SignInSpot, account: String?) {
        if (starting.put(spot, Unit) != null) return
        failures.remove(spot)
        val last = rows.lastOrNull(spot::isSigned)?.id
        session.act {
            try {
                noting(spot, after = last) {
                    val request = device.core.startLogin(spot.cli, account)
                    cards[request.login] = request.card
                }
            } finally {
                starting.remove(spot)
            }
        }
    }

    /** Adds the account, then signs it in, unless it is signed in already. Throws when it can't be added. */
    suspend fun add(agent: ChatAgent, name: String) {
        val before = device.details?.accounts.orEmpty().map { it.id }.toSet()
        device.core.addAgent(agent, name)
        session.act {
            // Its row says whether it is signed in already.
            repeat(100) {
                val added = device.details?.accounts.orEmpty().firstOrNull { it.id !in before }
                if (added != null && (added.state != SignInState.UNKNOWN || added.problem != null)) {
                    val cli = if (agent == ChatAgent.CODEX) SignInCli.CODEX else SignInCli.CLAUDE_CODE
                    if (added.state == SignInState.SIGNED_OUT) start(SignInSpot(cli, added.id), added.id)
                    return@act
                }
                delay(100)
            }
        }
    }

    /** An error goes into the account's row, never into a dialog. */
    private suspend fun noting(spot: SignInSpot, login: String? = null, after: String? = null, work: suspend () -> Unit) = try {
        work()
    } catch (error: kotlinx.coroutines.CancellationException) {
        throw error
    } catch (error: Exception) {
        failures[spot] = SignInProblem(error.words(), login, after)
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

    fun paste(spot: SignInSpot, login: LoginRow, code: String) {
        failures.remove(spot)
        session.act { noting(spot, login.id) { device.core.pasteLoginCode(login.id, code.trim()) } }
    }

    fun cancel(spot: SignInSpot, login: LoginRow) {
        failures.remove(spot)
        session.act { noting(spot, login.id) { device.core.cancelLogin(login.id) } }
    }

    companion object {
        /** The other device sends the link, so only a web page opens, never another app's scheme. */
        fun isWebLink(link: String) = link.startsWith("https://")
    }
}
