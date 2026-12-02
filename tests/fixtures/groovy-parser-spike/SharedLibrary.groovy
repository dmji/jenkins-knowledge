package org.example.pipeline

import groovy.transform.Field
import java.time.Duration

class Deployment implements Serializable {
    @Field
    static final Duration DEFAULT_TIMEOUT = Duration.ofMinutes(10)

    String environmentName

    Deployment(String environmentName) {
        this.environmentName = environmentName
    }

    Map<String, Object> metadata() {
        [
            environment: environmentName,
            timeout: DEFAULT_TIMEOUT,
        ]
    }

    def execute(Map options = [:], Closure<Boolean> condition = { true }) {
        def selected = options.collectEntries { key, value ->
            [(key.toString()): value]
        }

        selected.each { name, value ->
            echo "${name}=${value}"
        }

        condition.call()
    }
}
