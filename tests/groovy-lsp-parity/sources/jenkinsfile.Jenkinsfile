@Library('platform-lib') _
pipeline {
    agent any
    stages {
        stage('Build') {
            steps {
                script {
                    deployApp('staging')
                }
            }
        }
    }
}
