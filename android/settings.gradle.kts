// Author: Jaco Smit & Google Gemini
// Date: 2026-12-28
// Purpose: Gradle settings for Print to Markdown Android companion app.

pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "PrintToMarkdown"
include(":app")
