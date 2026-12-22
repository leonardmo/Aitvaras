package app.aitvaras.android.ui

import androidx.annotation.DrawableRes
import app.aitvaras.android.R
import app.aitvaras.tokens.AitvarasGlyph

/**
 * The drawable of every glyph in the set. Spelled out, so the compiler finds a
 * glyph without one and resource shrinking keeps them all.
 */
@get:DrawableRes
val AitvarasGlyph.drawable: Int
    get() = when (this) {
        AitvarasGlyph.Bug -> R.drawable.sym_bug_report
        AitvarasGlyph.Code -> R.drawable.sym_code
        AitvarasGlyph.Terminal -> R.drawable.sym_terminal
        AitvarasGlyph.Database -> R.drawable.sym_database
        AitvarasGlyph.Package -> R.drawable.sym_package_2
        AitvarasGlyph.Test -> R.drawable.sym_science
        AitvarasGlyph.Branch -> R.drawable.sym_fork_right
        AitvarasGlyph.Commit -> R.drawable.sym_commit
        AitvarasGlyph.PullRequest -> R.drawable.sym_merge_type
        AitvarasGlyph.Merge -> R.drawable.sym_merge
        AitvarasGlyph.Issue -> R.drawable.sym_error
        AitvarasGlyph.Review -> R.drawable.sym_difference
        AitvarasGlyph.Release -> R.drawable.sym_sell
        AitvarasGlyph.Ci -> R.drawable.sym_verified
        AitvarasGlyph.Document -> R.drawable.sym_description
        AitvarasGlyph.Note -> R.drawable.sym_sticky_note_2
        AitvarasGlyph.Pen -> R.drawable.sym_edit
        AitvarasGlyph.Book -> R.drawable.sym_menu_book
        AitvarasGlyph.Translate -> R.drawable.sym_translate
        AitvarasGlyph.Calendar -> R.drawable.sym_calendar_today
        AitvarasGlyph.Checklist -> R.drawable.sym_checklist
        AitvarasGlyph.Clock -> R.drawable.sym_schedule
        AitvarasGlyph.Flag -> R.drawable.sym_flag
        AitvarasGlyph.Target -> R.drawable.sym_target
        AitvarasGlyph.Search -> R.drawable.sym_search
        AitvarasGlyph.Chart -> R.drawable.sym_bar_chart
        AitvarasGlyph.Table -> R.drawable.sym_table
        AitvarasGlyph.Globe -> R.drawable.sym_language
        AitvarasGlyph.School -> R.drawable.sym_school
        AitvarasGlyph.Idea -> R.drawable.sym_lightbulb
        AitvarasGlyph.Flashcards -> R.drawable.sym_style
        AitvarasGlyph.Math -> R.drawable.sym_functions
        AitvarasGlyph.House -> R.drawable.sym_home
        AitvarasGlyph.Server -> R.drawable.sym_hard_drive
        AitvarasGlyph.Network -> R.drawable.sym_wifi
        AitvarasGlyph.Laptop -> R.drawable.sym_laptop_mac
        AitvarasGlyph.Phone -> R.drawable.sym_mobile
        AitvarasGlyph.Key -> R.drawable.sym_key
        AitvarasGlyph.Chat -> R.drawable.sym_chat_bubble
        AitvarasGlyph.Person -> R.drawable.sym_person
        AitvarasGlyph.Group -> R.drawable.sym_group
        AitvarasGlyph.Mail -> R.drawable.sym_mail
        AitvarasGlyph.Wallet -> R.drawable.sym_account_balance_wallet
        AitvarasGlyph.Cart -> R.drawable.sym_shopping_cart
        AitvarasGlyph.Gift -> R.drawable.sym_redeem
        AitvarasGlyph.Trip -> R.drawable.sym_luggage
        AitvarasGlyph.Map -> R.drawable.sym_map
        AitvarasGlyph.Pin -> R.drawable.sym_location_on
        AitvarasGlyph.Hiking -> R.drawable.sym_hiking
        AitvarasGlyph.Bike -> R.drawable.sym_directions_bike
        AitvarasGlyph.Running -> R.drawable.sym_directions_run
        AitvarasGlyph.Heart -> R.drawable.sym_favorite
        AitvarasGlyph.Food -> R.drawable.sym_skillet
        AitvarasGlyph.Fitness -> R.drawable.sym_fitness_center
        AitvarasGlyph.Photo -> R.drawable.sym_photo_camera
        AitvarasGlyph.Music -> R.drawable.sym_headphones
        AitvarasGlyph.Video -> R.drawable.sym_videocam
        AitvarasGlyph.Palette -> R.drawable.sym_brush
        AitvarasGlyph.Star -> R.drawable.sym_star
        AitvarasGlyph.Folder -> R.drawable.sym_folder
        AitvarasGlyph.Gear -> R.drawable.sym_settings
        AitvarasGlyph.Puzzle -> R.drawable.sym_extension
    }
