package app.aitvaras.android.ui.settings

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.PersistableBundle
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SignIns
import app.aitvaras.android.session.ended
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.GroupNote
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.Segments
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.activity.WaitingCardView
import app.aitvaras.android.ui.chat.AskCard
import app.aitvaras.android.ui.chat.CardButton
import app.aitvaras.android.ui.chat.CardTone
import app.aitvaras.android.ui.chat.RiskLine
import app.aitvaras.android.ui.chat.SecretField
import app.aitvaras.android.ui.chat.command
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.LoginRow
import uniffi.aitvaras_viewmodels.LoginStage
import uniffi.aitvaras_viewmodels.SignInCli
import uniffi.aitvaras_viewmodels.SignInState

val ChatAgent.cli get() = if (this == ChatAgent.CODEX) SignInCli.CODEX else SignInCli.CLAUDE_CODE

/** The agents of a device: each account with its sign-in, Add agent, then the sign-ins in progress (agents.md, "Account profiles"). */
@Composable
fun AgentRows(session: Session, device: PairedDevice) {
    val details = device.details ?: return
    val signIns = device.signIns(session)
    var options by remember { mutableStateOf<AgentAccount?>(null) }
    var renaming by remember { mutableStateOf<AgentAccount?>(null) }
    var removing by remember { mutableStateOf<AgentAccount?>(null) }
    var adding by remember { mutableStateOf(false) }
    Group(title = "Agents") {
        for (account in details.accounts) ListRow(
            account.title,
            when (account.state) {
                SignInState.SIGNED_IN -> account.modelsProblem ?: "Signed in"
                SignInState.SIGNED_OUT -> "Not signed in"
                SignInState.API_KEY -> "Signed in with an API key. Sign In switches to your subscription."
                SignInState.MISSING -> "Not installed"
                // Not checked yet: never shown as signed out.
                SignInState.UNKNOWN -> account.problem ?: "Checking…"
            },
            symbol = R.drawable.sym_cloud, onClick = { options = account },
        ) { SignInStatus(account.state, account.checksAgain, signIns, signIns.isBusy(account.agent.cli, account.id)) { signIns.start(account.agent.cli, account.id) } }
        details.clis.firstOrNull { it.cli == SignInCli.GIT_HUB && it.state != SignInState.MISSING }?.let { gitHub ->
            ListRow(gitHub.title, gitHub.problem ?: "For pull requests and private repositories", symbol = R.drawable.sym_commit) {
                SignInStatus(gitHub.state, gitHub.problem != null, signIns, signIns.isBusy(SignInCli.GIT_HUB, null)) { signIns.start(SignInCli.GIT_HUB, null) }
            }
        }
        details.pi?.let { pi ->
            ListRow("Pi", if (pi.found) "Version ${pi.version}. Comes with Aitvaras, for local models." else "Missing from Aitvaras on ${device.row.name}, so local models can't run there.", symbol = R.drawable.sym_extension)
        }
        ListRow("Add agent", if (details.accounts.isEmpty() && !(LocalModels.only(details) && LocalModels.mayRun(details.modelServers))) "Chats on ${device.row.name} need one." else "", symbol = R.drawable.sym_add, onClick = { adding = true }) { Next() }
    }
    for (login in details.logins) Box(Modifier.padding(bottom = T.Space.xl)) { SignInCard(session, device, signIns, login) }
    options?.let { account ->
        Sheet(account.title, { options = null }) {
            MenuRow("Rename", R.drawable.sym_edit) {
                options = null
                renaming = account
            }
            MenuRow("Remove…", R.drawable.sym_delete, danger = true) {
                options = null
                removing = account
            }
        }
    }
    renaming?.let { account ->
        TextDialog("Rename ${account.title}", account.name, 60, "Name, such as Work", close = { renaming = null }) {
            if (it.isNotEmpty()) session.act { device.core.renameAgent(account.id, it) }
        }
    }
    removing?.let { account ->
        Ask(
            "Remove ${account.title}?", { removing = null },
            confirm = {
                AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                    removing = null
                    session.act { device.core.removeAgent(account.id) }
                }
            },
        ) { AskText("It's signed out and new chats can't use it. Its chats stay readable.") }
    }
    if (adding) AddAgent(session, device) { adding = false }
}

/** Its CLI couldn't say whether it is signed in, or which models it has: Try Again asks it again. */
internal val AgentAccount.checksAgain get() = problem != null || state == SignInState.SIGNED_IN && modelsProblem != null

/** Only what can be done; the row says how it stands. */
@Composable
private fun SignInStatus(state: SignInState, unchecked: Boolean, signIns: SignIns, busy: Boolean, signIn: () -> Unit) {
    if (unchecked) return AitvarasButton("Try Again", small = true, onClick = { signIns.checkAgain() })
    if (state == SignInState.API_KEY || state == SignInState.SIGNED_OUT) AitvarasButton("Sign In…", enabled = !busy, small = true, onClick = signIn)
}

@Composable
private fun AddAgent(session: Session, device: PairedDevice, close: () -> Unit) {
    val details = device.details ?: return
    var agent by remember { mutableStateOf(ChatAgent.CLAUDE_CODE) }
    var name by remember { mutableStateOf("") }
    var adding by remember { mutableStateOf(false) }
    val cli = details.clis.firstOrNull { it.cli == agent.cli }
    val program = details.programs.orEmpty().firstOrNull { it.agent == agent }
    val needsName = details.accounts.any { it.agent == agent }
    Sheet("Add an agent on ${device.row.name}", close) {
        Segments(listOf(ChatAgent.CLAUDE_CODE, ChatAgent.CODEX).map { Option(it, it.title) }, agent) { agent = it }
        Column(Modifier.padding(top = 14.dp), verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
            if (cli?.state == SignInState.MISSING && program?.offersInstall == true) {
                AgentInstall(session, device, program)
            } else if (cli?.state == SignInState.MISSING) {
                Text("${agent.title} isn't installed on ${device.row.name}. Install it there, then come back.", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
                details.tools.firstOrNull { it.name == cli.title }?.install?.let { command ->
                    SelectionContainer { Text(command, color = T.Color.Text.primary(), style = TypeRole.Footnote.style().copy(fontFamily = FontFamily.Monospace)) }
                }
            } else if (needsName) {
                var field by rememberField(name)
                WellField(field, "Name, such as Work") {
                    field = it
                    name = it.text.take(60)
                }
                GroupNote("${agent.title} is set up here already. This adds another account.")
            }
            AitvarasButton(
                "Add", Modifier.fillMaxWidth(), ButtonKind.Primary,
                enabled = !adding && cli != null && cli.state != SignInState.MISSING && (!needsName || name.isNotBlank()),
            ) {
                adding = true
                session.act {
                    try {
                        device.core.addAgent(agent, if (needsName) name.trim() else "")
                        close()
                    } finally {
                        adding = false
                    }
                }
            }
        }
    }
}

/** One sign-in, from its approval to its end. The device's own CLI signs in; this card only carries the link and the code. */
@Composable
private fun SignInCard(session: Session, device: PairedDevice, signIns: SignIns, login: LoginRow) {
    val inputs = remember(login.id) { CardInputs() }
    val approval = signIns.card(login)
    if (login.stage == LoginStage.APPROVAL && approval != null) return WaitingCardView(session, device, approval, inputs)
    AskCard(
        R.drawable.sym_key, "Signing in ${login.title}",
        when (login.stage) {
            LoginStage.APPROVAL -> "Waiting for approval on ${device.row.name}."
            LoginStage.STARTING -> "Starting ${login.title} on ${device.row.name}…"
            LoginStage.WAITING -> null
            LoginStage.SIGNED_IN -> "Signed in"
            LoginStage.EXPIRED -> login.message ?: "The sign-in window closed. Start again."
            LoginStage.CANCELLED -> login.message ?: "Cancelled."
            LoginStage.FAILED -> login.message ?: "The sign-in didn't work."
        },
        if (login.stage == LoginStage.WAITING) CardTone.NeedsYou else CardTone.Quiet,
        if (login.stage.ended) emptyList() else listOf(CardButton("Cancel", ButtonKind.Secondary) { signIns.cancel(login) }),
        inputs,
        body = if (login.stage != LoginStage.WAITING) null else ({ SignInSteps(session, signIns, login) }),
    )
}

@Composable
private fun SignInSteps(session: Session, signIns: SignIns, login: LoginRow) {
    val context = LocalContext.current
    var code by remember { mutableStateOf("") }
    var asksCode by remember { mutableStateOf(false) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(30_000)
            now = System.currentTimeMillis()
        }
    }
    fun browse(link: String) {
        if (!SignIns.isWebLink(link)) return
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link)).addCategory(Intent.CATEGORY_BROWSABLE))
        } catch (_: ActivityNotFoundException) {
            session.lastError = "This phone has no browser to open the sign-in page."
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
        signIns.problem(login)?.let { Box(Modifier.clip(RoundedCornerShape(T.Radius.smTouch))) { RiskLine(R.drawable.sym_warning, it, it) } }
        val host = login.linkHost
        if (host != null && login.link != null) {
            Column {
                Text("Sign in at", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                Text(host, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold))
            }
            if (signIns.offersBrowser(login)) AitvarasButton("Open in Browser", Modifier.fillMaxWidth(), ButtonKind.Primary) { session.act { signIns.open(login, ::browse) } }
        }
        login.deviceCode?.let { shown ->
            ListRow(shown, "The code the page asks for") {
                LineButton("Copy") {
                    val clip = ClipData.newPlainText("Sign-in code", shown)
                    clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
                    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
                }
            }
        }
        if (login.acceptsCode) {
            if (asksCode || !signIns.offersBrowser(login)) {
                login.fallbackLink?.let { link -> LineButton("Open the page with the code") { browse(link) } }
                SecretField("Paste the code", code) { code = it }
                AitvarasButton("Send", enabled = code.isNotBlank()) {
                    val sent = code
                    // The code never stays on screen or in state.
                    code = ""
                    signIns.paste(login, sent)
                }
            } else LineButton("Use a code instead") { asksCode = true }
        }
        val left = (login.expiresMs.toLong() - now) / 60_000
        Text(if (left > 0) "Expires in $left min" else "Expires soon", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    }
}
