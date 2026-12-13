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

// Exercise the same hosted PR response on both native clients.
tasks.processTestResources {
    from("../../ios/SheprdRemoteCore/Tests/SheprdGitHubTests/Fixtures/github/hosted_review.json")
}
