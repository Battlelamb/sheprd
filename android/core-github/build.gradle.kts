plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
}

kotlin {
    jvmToolchain(21)
}

dependencies {
    api(project(":core-model"))
    implementation(libs.okhttp)
    testImplementation(libs.junit)
}

// The same GitHub task queries ship in both native clients.
sourceSets.main {
    resources.srcDir("../../ios/SheprdRemoteCore/Sources/SheprdGitHub/Projects")
}

sourceSets.test {
    resources.srcDir("../../ios/SheprdRemoteCore/Tests/SheprdGitHubTests/Fixtures")
}

// Exercise the same hosted PR response on both native clients.
tasks.processTestResources {
    from("../../ios/SheprdRemoteCore/Tests/SheprdGitHubTests/Fixtures/github/hosted_review.json")
}
