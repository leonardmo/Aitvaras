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
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SignIns
import app.aitvaras.android.session.ended
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.activity.WaitingCardView
import app.aitvaras.android.ui.chat.AskCard
import app.aitvaras.android.ui.chat.CardButton
import app.aitvaras.android.ui.chat.CardTone
import app.aitvaras.android.ui.chat.LineButton
import app.aitvaras.android.ui.chat.RiskLine
import app.aitvaras.android.ui.chat.title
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
    Column {
        GroupTitle("Agents")
        for (account in details.accounts) ListRow(
            account.title,
            if (account.state == SignInState.API_KEY) "Signed in with an API key. Sign In switches to your subscription." else account.version?.let { "Version $it" }.orEmpty(),
            onClick = { options = account },
        ) { SignInStatus(account.state, signIns.isBusy(account.agent.cli, account.id)) { signIns.start(account.agent.cli, account.id) } }
        ListRow("Add agent", if (details.accounts.isEmpty()) "Chats on ${device.row.name} need one." else "Another agent or account", symbol = R.drawable.sym_add, onClick = { adding = true })
        details.clis.firstOrNull { it.cli == SignInCli.GIT_HUB && it.state != SignInState.MISSING }?.let { gitHub ->
            ListRow(gitHub.title, "For pull requests and private repositories.") {
                SignInStatus(gitHub.state, signIns.isBusy(SignInCli.GIT_HUB, null)) { signIns.start(SignInCli.GIT_HUB, null) }
            }
        }
        for (login in details.logins) Box(Modifier.padding(horizontal = T.Space.lg, vertical = T.Space.sm)) { SignInCard(session, device, signIns, login) }
    }
    options?.let { account ->
        Sheet(account.title, { options = null }) {
            ListRow("Rename", symbol = R.drawable.sym_edit, onClick = {
                options = null
                renaming = account
            })
            ListRow("Remove…", symbol = R.drawable.sym_delete, onClick = {
                options = null
                removing = account
            })
        }
    }
    renaming?.let { account ->
        TextDialog("Rename ${account.title}", account.name, 60, "Name, such as Work", close = { renaming = null }) {
            if (it.isNotEmpty()) session.act { device.core.renameAgent(account.id, it) }
        }
    }
    removing?.let { account ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text("Remove ${account.title}?", style = TypeRole.Title3.style(T.FontWeight.semibold)) },
            text = { Text("It's signed out and new chats can't use it. Its chats stay readable.", style = TypeRole.Body.style()) },
            confirmButton = {
                AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                    removing = null
                    session.act { device.core.removeAgent(account.id) }
                }
            },
            dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain) { removing = null } },
        )
    }
    if (adding) AddAgent(session, device) { adding = false }
}

@Composable
private fun SignInStatus(state: SignInState, busy: Boolean, signIn: () -> Unit) = when (state) {
    SignInState.SIGNED_IN -> Symbol(R.drawable.sym_check_circle, label = "Signed in", tint = T.Color.State.finished())
    SignInState.MISSING -> Text("Not installed", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    // Not checked yet: never shown as signed out.
    SignInState.UNKNOWN -> Text("Checking…", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    SignInState.API_KEY, SignInState.SIGNED_OUT -> AitvarasButton("Sign In…", enabled = !busy, onClick = signIn)
}

@Composable
private fun AddAgent(session: Session, device: PairedDevice, close: () -> Unit) {
    val details = device.details ?: return
    var agent by remember { mutableStateOf(ChatAgent.CLAUDE_CODE) }
    var name by remember { mutableStateOf("") }
    var adding by remember { mutableStateOf(false) }
    val cli = details.clis.firstOrNull { it.cli == agent.cli }
    val needsName = details.accounts.any { it.agent == agent }
    Sheet("Add an agent on ${device.row.name}", close) {
        OptionList(ChatAgent.entries.map { Option(it, it.title) }, agent) { agent = it }
        Column(Modifier.padding(T.Space.lg), verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
            if (cli?.state == SignInState.MISSING) {
                Text("${agent.title} isn't installed on ${device.row.name}. Install it there, then come back.", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
                details.tools.firstOrNull { it.name == cli.title }?.install?.let { command ->
                    SelectionContainer { Text(command, color = T.Color.Text.primary(), style = TypeRole.Footnote.style().copy(fontFamily = FontFamily.Monospace)) }
                }
            } else if (needsName) OutlinedTextField(
                name, { name = it.take(60) }, Modifier.fillMaxWidth(), singleLine = true, label = { Text("Name, such as Work") },
                supportingText = { Text("${agent.title} is set up here already. This adds another account.") },
            )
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
        signIns.problem(login)?.let { RiskLine(R.drawable.sym_warning, it, it) }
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
                OutlinedTextField(
                    code, { code = it }, Modifier.fillMaxWidth(), singleLine = true, label = { Text("Paste the code") },
                    visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
                )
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
