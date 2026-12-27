package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.SubchatRow
import uniffi.aitvaras_viewmodels.SubchatsPatch
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.GrantRow
import uniffi.aitvaras_viewmodels.McpServerRow
import uniffi.aitvaras_viewmodels.McpServersPatch
import uniffi.aitvaras_viewmodels.MemoryPageRow
import uniffi.aitvaras_viewmodels.MemoryPatch
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.MirrorsPatch
import uniffi.aitvaras_viewmodels.PermissionsPatch
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingsPatch

// Each keyed screen's patches as list edits: one function per screen.

fun ProjectsPatch.edit(): ListEdit<ProjectRow> = when (this) {
    is ProjectsPatch.Reset -> ListEdit.Reset(rows)
    is ProjectsPatch.Insert -> ListEdit.Insert(index.toInt(), row)
    is ProjectsPatch.Remove -> ListEdit.Remove(index.toInt())
    is ProjectsPatch.Update -> ListEdit.Update(index.toInt(), row)
}

fun ChatsPatch.edit(): ListEdit<ChatSummary> = when (this) {
    is ChatsPatch.Reset -> ListEdit.Reset(chats)
    is ChatsPatch.Insert -> ListEdit.Insert(index.toInt(), chat)
    is ChatsPatch.Remove -> ListEdit.Remove(index.toInt())
    is ChatsPatch.Update -> ListEdit.Update(index.toInt(), chat)
}

fun SubchatsPatch.edit(): ListEdit<SubchatRow> = when (this) {
    is SubchatsPatch.Reset -> ListEdit.Reset(subchats)
    is SubchatsPatch.Insert -> ListEdit.Insert(index.toInt(), subchat)
    is SubchatsPatch.Remove -> ListEdit.Remove(index.toInt())
    is SubchatsPatch.Update -> ListEdit.Update(index.toInt(), subchat)
}

fun ApprovalsPatch.edit(): ListEdit<ApprovalCardView> = when (this) {
    is ApprovalsPatch.Reset -> ListEdit.Reset(cards)
    is ApprovalsPatch.Insert -> ListEdit.Insert(index.toInt(), card)
    is ApprovalsPatch.Remove -> ListEdit.Remove(index.toInt())
    is ApprovalsPatch.Update -> ListEdit.Update(index.toInt(), card)
}

fun MemoryPatch.edit(): ListEdit<MemoryPageRow> = when (this) {
    is MemoryPatch.Reset -> ListEdit.Reset(rows)
    is MemoryPatch.Insert -> ListEdit.Insert(index.toInt(), row)
    is MemoryPatch.Remove -> ListEdit.Remove(index.toInt())
    is MemoryPatch.Update -> ListEdit.Update(index.toInt(), row)
}

fun SettingsPatch.edit(): ListEdit<SettingRow> = when (this) {
    is SettingsPatch.Reset -> ListEdit.Reset(rows)
    is SettingsPatch.Insert -> ListEdit.Insert(index.toInt(), row)
    is SettingsPatch.Remove -> ListEdit.Remove(index.toInt())
    is SettingsPatch.Update -> ListEdit.Update(index.toInt(), row)
}

fun PermissionsPatch.edit(): ListEdit<GrantRow> = when (this) {
    is PermissionsPatch.Reset -> ListEdit.Reset(rows)
    is PermissionsPatch.Insert -> ListEdit.Insert(index.toInt(), row)
    is PermissionsPatch.Remove -> ListEdit.Remove(index.toInt())
    is PermissionsPatch.Update -> ListEdit.Update(index.toInt(), row)
}

fun MirrorsPatch.edit(): ListEdit<MirroredChat> = when (this) {
    is MirrorsPatch.Reset -> ListEdit.Reset(chats)
    is MirrorsPatch.Insert -> ListEdit.Insert(index.toInt(), chat)
    is MirrorsPatch.Remove -> ListEdit.Remove(index.toInt())
    is MirrorsPatch.Update -> ListEdit.Update(index.toInt(), chat)
}

fun McpServersPatch.edit(): ListEdit<McpServerRow> = when (this) {
    is McpServersPatch.Reset -> ListEdit.Reset(rows)
    is McpServersPatch.Insert -> ListEdit.Insert(index.toInt(), row)
    is McpServersPatch.Remove -> ListEdit.Remove(index.toInt())
    is McpServersPatch.Update -> ListEdit.Update(index.toInt(), row)
}
