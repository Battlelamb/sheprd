package org.sheprd.github

import org.sheprd.model.GitPullHandoff

/** Navigation alone cannot authorize writes. Check the fresh viewer and both sides. */
fun GitPullHandoff.matches(review: HostedReview) =
    valid && server.equals(review.target.host, true) && number == review.target.number &&
        baseRepository.equals(review.target.fullRepo, true) && account.equals(review.login, true) &&
        headRepository.equals(review.headRepository, true) && headRef == review.branch && baseRef == review.base &&
        headOid == review.head && baseOid == review.baseOid
