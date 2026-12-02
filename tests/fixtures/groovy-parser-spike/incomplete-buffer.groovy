@Library('platform-lib') _

pipeline {
    stages {
        stage('Build') {
            steps {
                script {
                    def version = libraryVersion(
                    sh "make build VERSION=${vers
                }
            }
        }
    }
